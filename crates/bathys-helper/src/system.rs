// SPDX-License-Identifier: GPL-2.0-or-later
//! What the helper asks of the system, behind small traits that tests stand in for: logind
//! (SPEC §11.7), the administrator group and PAM (§12 Approval), the clock, and systemd-run
//! (§12 Running).

use std::ffi::{CStr, CString};
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use zbus::proxy::CacheProperties;
use zbus::zvariant::OwnedObjectPath;

use crate::files::check_program;

pub const SYSTEMD_RUN: &str = "/usr/bin/systemd-run";
pub const ENV: &str = "/usr/bin/env";
/// stdout and stderr are each cut here (§12 Running).
pub const OUTPUT_MAX: usize = 64 * 1024;
/// The helper's runtime directory (its unit's `RuntimeDirectory=`: root, 0700, gone when the
/// helper stops), where systemd writes a run's stdout and stderr.
pub const OUT_DIR: &str = "/run/bathysphere-helper";
const BUS_WITHIN: Duration = Duration::from_secs(5);

/// seat0's active session, as the §11.7 check reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub uid: u32,
    pub remote: bool,
    pub class: String,
    pub state: String,
}

pub trait Logind {
    /// Reads seat0's active session anew (never cached); an error when it has none.
    fn seat0(&self) -> io::Result<Session>;
}

pub trait Auth {
    /// Whether `uid` is in the administrator group: `wheel`, else `sudo`.
    fn is_admin(&self, uid: u32) -> bool;
    /// Whether PAM service `bathysphere-helper` accepts `password` for `uid`'s account.
    fn password_ok(&self, uid: u32, password: &str) -> bool;
}

pub trait Clock {
    /// Monotonic time, for the lockout and durations.
    fn now(&self) -> Instant;
    /// Unix ms, for what is stored and logged.
    fn unix_ms(&self) -> u64;
}

pub trait Runner {
    /// Runs the systemd-run command line the helper built.
    fn run(&self, argv: &[String]) -> io::Result<Ran>;
}

/// What a run gave back: stdout and stderr cut at [`OUTPUT_MAX`] each.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub elapsed: Duration,
}

/// The real system.
pub struct System;

impl Logind for System {
    fn seat0(&self) -> io::Result<Session> {
        on_bus(async { seat0(&zbus::Connection::system().await?).await })
    }
}

/// Runs a bus query on a runtime of its own, giving up after 5 s.
fn on_bus<T>(query: impl Future<Output = zbus::Result<T>>) -> io::Result<T> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    match rt.block_on(async { tokio::time::timeout(BUS_WITHIN, query).await }) {
        Ok(answer) => answer.map_err(io::Error::other),
        Err(late) => Err(io::Error::new(io::ErrorKind::TimedOut, late)),
    }
}

async fn properties<'a>(conn: &zbus::Connection, path: &'a str, interface: &'a str) -> zbus::Result<zbus::Proxy<'a>> {
    zbus::proxy::Builder::new(conn)
        .destination("org.freedesktop.login1")?
        .path(path)?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

/// logind's `Seat.ActiveSession` of seat0, then that session's `User`, `Remote`, `Class` and
/// `State` (org.freedesktop.login1(5)).
pub async fn seat0(conn: &zbus::Connection) -> zbus::Result<Session> {
    let seat = properties(conn, "/org/freedesktop/login1/seat/seat0", "org.freedesktop.login1.Seat").await?;
    let (id, path): (String, OwnedObjectPath) = seat.get_property("ActiveSession").await?;
    if id.is_empty() {
        return Err(zbus::Error::Failure("seat0 has no active session".into()));
    }
    let session = properties(conn, path.as_str(), "org.freedesktop.login1.Session").await?;
    let (uid, _): (u32, OwnedObjectPath) = session.get_property("User").await?;
    Ok(Session {
        uid,
        remote: session.get_property("Remote").await?,
        class: session.get_property("Class").await?,
        state: session.get_property("State").await?,
    })
}

/// The administrator group's gid: `wheel` where it exists, else `sudo`.
pub fn admin_gid(gid_of: impl Fn(&CStr) -> Option<u32>) -> Option<u32> {
    gid_of(c"wheel").or_else(|| gid_of(c"sudo"))
}

/// `uid`'s user name and primary gid.
pub fn account(uid: u32) -> Option<(CString, u32)> {
    let mut buf = vec![0 as libc::c_char; 16384];
    // SAFETY: an all-zero passwd is a valid value for getpwuid_r to fill in.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: every pointer is valid and buf.len() is the size of buf.
    let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut found) };
    if rc != 0 || found.is_null() {
        return None;
    }
    // SAFETY: on success pw_name points at a NUL-terminated string inside buf.
    Some((unsafe { CStr::from_ptr(pw.pw_name) }.to_owned(), pw.pw_gid))
}

/// The gid of the group called `name`.
pub fn group_gid(name: &CStr) -> Option<u32> {
    let mut buf = vec![0 as libc::c_char; 65536];
    // SAFETY: an all-zero group is a valid value for getgrnam_r to fill in.
    let mut gr: libc::group = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: every pointer is valid and buf.len() is the size of buf.
    let rc = unsafe { libc::getgrnam_r(name.as_ptr(), &mut gr, buf.as_mut_ptr(), buf.len(), &mut found) };
    (rc == 0 && !found.is_null()).then_some(gr.gr_gid)
}

/// Every group of `user`, whose primary group is `gid` (getgrouplist(3)).
pub fn groups(user: &CStr, gid: u32) -> Vec<u32> {
    let mut size: libc::c_int = 64;
    while size <= 65536 {
        let mut list = vec![0 as libc::gid_t; size as usize];
        let mut count = size;
        // SAFETY: list holds `count` gids, and getgrouplist writes at most that many.
        if unsafe { libc::getgrouplist(user.as_ptr(), gid, list.as_mut_ptr(), &mut count) } >= 0 {
            list.truncate(count.max(0) as usize);
            return list;
        }
        size = count.max(size * 2);
    }
    Vec::new()
}

impl Auth for System {
    fn is_admin(&self, uid: u32) -> bool {
        let Some((name, gid)) = account(uid) else { return false };
        admin_gid(group_gid).is_some_and(|admin| groups(&name, gid).contains(&admin))
    }

    fn password_ok(&self, uid: u32, password: &str) -> bool {
        match (account(uid), CString::new(password)) {
            (Some((name, _)), Ok(password)) => pam::authenticate(None, &name, &password),
            _ => false,
        }
    }
}

impl Clock for System {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn unix_ms(&self) -> u64 {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
    }
}

impl Runner for System {
    fn run(&self, argv: &[String]) -> io::Result<Ran> {
        for program in [SYSTEMD_RUN, ENV] {
            check_program(program).map_err(io::Error::other)?;
        }
        run_to_files(argv, Path::new(OUT_DIR))
    }
}

/// Runs `argv`, a systemd-run line whose command appends its stdout and stderr to the files
/// `stdout` and `stderr` in `dir`, and reads them back: not through pipes, which systemd-run
/// would hand to systemd over the system bus, and Fedora's SELinux policy lets the bus refuse
/// the helper's. Both files go before the run, so nothing left there (a symlink) can turn
/// systemd's write elsewhere, and after it. While the command runs, each is cut back to
/// [`OUTPUT_MAX`] bytes every 50 ms, so a command that prints a lot cannot fill `/run`, which is
/// in memory. systemd-run's own output follows the command's.
pub fn run_to_files(argv: &[String], dir: &Path) -> io::Result<Ran> {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Err(io::Error::other(format!("{} is missing: install the helper again", dir.display())));
    }
    let files = [dir.join("stdout"), dir.join("stderr")];
    let remove = |p: &Path| match fs::remove_file(p) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    for f in &files {
        remove(f)?;
    }
    let done = AtomicBool::new(false);
    let (ran, cut) = std::thread::scope(|s| {
        let trim = s.spawn(|| {
            let mut cut = false;
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
                for f in &files {
                    cut |= open_own(f, true).is_some_and(|f| f.set_len(OUTPUT_MAX as u64).is_ok());
                }
            }
            cut
        });
        let ran = capture(argv);
        done.store(true, Ordering::Relaxed);
        (ran, trim.join().unwrap_or(true))
    });
    let ran = ran?;
    let ((mut out, cut_out), (mut err, cut_err)) = (output(&files[0]), output(&files[1]));
    for f in &files {
        let _ = remove(f);
    }
    out.extend_from_slice(ran.stdout.as_bytes());
    err.extend_from_slice(ran.stderr.as_bytes());
    let mut truncated = ran.truncated || cut || cut_out || cut_err;
    let (stdout, stderr) = (text(&out, &mut truncated), text(&err, &mut truncated));
    Ok(Ran { stdout, stderr, truncated, ..ran })
}

/// An output file: only a regular file of the helper's own uid with no other link, opened without
/// following a symlink or waiting on a FIFO; to write, only one over [`OUTPUT_MAX`] bytes.
fn open_own(path: &Path, over: bool) -> Option<fs::File> {
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let f = OpenOptions::new().read(!over).write(over).custom_flags(flags).open(path).ok()?;
    let m = f.metadata().ok()?;
    let own = m.is_file() && m.uid() == rustix::process::geteuid().as_raw() && m.nlink() == 1;
    (own && (!over || m.len() > OUTPUT_MAX as u64)).then_some(f)
}

/// The first [`OUTPUT_MAX`] bytes of an output file (reading no further); nothing if it is not one.
fn output(path: &Path) -> (Vec<u8>, bool) {
    keep(open_own(path, false).map(|f| f.take(OUTPUT_MAX as u64 + 1)))
}

/// Runs `argv` with stdin `/dev/null`, an empty environment and cwd `/`, keeping at most
/// [`OUTPUT_MAX`] bytes of stdout and of stderr as text (`truncated` when either was cut).
pub fn capture(argv: &[String]) -> io::Result<Ran> {
    let start = Instant::now();
    let (program, args) = argv.split_first().ok_or(io::ErrorKind::InvalidInput)?;
    let mut command = Command::new(program);
    command.args(args).env_clear().current_dir("/").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Every descriptor above stderr closes at exec, also one a library (a PAM module, say) opened
    // without O_CLOEXEC. SAFETY: between fork and exec the child makes only this syscall.
    let cloexec = || match unsafe {
        libc::syscall(libc::SYS_close_range, 3, libc::c_uint::MAX as libc::c_long, libc::CLOSE_RANGE_CLOEXEC)
    } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    };
    let mut child = unsafe { command.pre_exec(cloexec) }.spawn()?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let ((stdout, cut_out), (stderr, cut_err)) = std::thread::scope(|s| {
        let reader = s.spawn(|| keep(out));
        let err = keep(err);
        (reader.join().unwrap_or_default(), err)
    });
    let status = child.wait()?;
    let mut truncated = cut_out || cut_err;
    let (stdout, stderr) = (text(&stdout, &mut truncated), text(&stderr, &mut truncated));
    Ok(Ran { code: status.code().unwrap_or(-1), stdout, stderr, truncated, elapsed: start.elapsed() })
}

/// `bytes` as text of at most [`OUTPUT_MAX`] bytes: invalid UTF-8 becomes U+FFFD, which can make
/// it longer, so it is cut again at a char boundary (`cut` then).
fn text(bytes: &[u8], cut: &mut bool) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if text.len() > OUTPUT_MAX {
        let end = (0..=OUTPUT_MAX).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
        text.truncate(end);
        *cut = true;
    }
    text
}

/// Reads to the end, keeping the first [`OUTPUT_MAX`] bytes.
fn keep(from: Option<impl Read>) -> (Vec<u8>, bool) {
    let (mut kept, mut cut, mut buf) = (Vec::new(), false, [0u8; 8192]);
    let Some(mut from) = from else { return (kept, cut) };
    loop {
        match from.read(&mut buf) {
            Ok(0) => return (kept, cut),
            Ok(n) => {
                let room = OUTPUT_MAX - kept.len();
                kept.extend_from_slice(&buf[..n.min(room)]);
                cut |= n > room;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return (kept, cut),
        }
    }
}

/// Linux-PAM, declared here (no headers needed): `pam_start_confdir` (Linux-PAM 1.4), then
/// `pam_authenticate` and `pam_acct_mgmt`.
pub mod pam {
    use std::ffi::CStr;
    use std::ptr;

    use libc::{c_char, c_int, c_void};

    #[repr(C)]
    struct Message {
        style: c_int,
        text: *const c_char,
    }

    #[repr(C)]
    struct Response {
        resp: *mut c_char,
        retcode: c_int,
    }

    type Converse = unsafe extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int;

    #[repr(C)]
    struct Conv {
        conv: Converse,
        data: *mut c_void,
    }

    #[link(name = "libpam.so.0", kind = "dylib", modifiers = "+verbatim")]
    extern "C" {
        fn pam_start_confdir(
            service: *const c_char,
            user: *const c_char,
            conv: *const Conv,
            confdir: *const c_char,
            pamh: *mut *mut c_void,
        ) -> c_int;
        fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
        fn pam_acct_mgmt(pamh: *mut c_void, flags: c_int) -> c_int;
        fn pam_end(pamh: *mut c_void, status: c_int) -> c_int;
    }

    const SUCCESS: c_int = 0;
    const BUF_ERR: c_int = 5;
    const CONV_ERR: c_int = 19;
    const PROMPT_ECHO_OFF: c_int = 1;
    const ERROR_MSG: c_int = 3;
    const TEXT_INFO: c_int = 4;
    const MAX_MESSAGES: c_int = 32;

    /// The PAM service: `/etc/pam.d/bathysphere-helper` (§12).
    pub const SERVICE: &CStr = c"bathysphere-helper";

    /// Answers every hidden prompt with the password and refuses any other prompt.
    unsafe extern "C" fn converse(
        n: c_int,
        messages: *mut *const Message,
        out: *mut *mut Response,
        password: *mut c_void,
    ) -> c_int {
        if n <= 0 || n > MAX_MESSAGES || messages.is_null() || out.is_null() {
            return CONV_ERR;
        }
        let replies = libc::calloc(n as usize, size_of::<Response>()) as *mut Response;
        if replies.is_null() {
            return BUF_ERR;
        }
        for i in 0..n as usize {
            let message = *messages.add(i);
            let code = match (*message).style {
                PROMPT_ECHO_OFF => {
                    (*replies.add(i)).resp = libc::strdup(password as *const c_char);
                    if (*replies.add(i)).resp.is_null() {
                        BUF_ERR
                    } else {
                        SUCCESS
                    }
                }
                ERROR_MSG | TEXT_INFO => SUCCESS,
                _ => CONV_ERR,
            };
            if code != SUCCESS {
                for j in 0..=i {
                    libc::free((*replies.add(j)).resp as *mut c_void);
                }
                libc::free(replies as *mut c_void);
                return code;
            }
        }
        *out = replies;
        SUCCESS
    }

    /// Whether PAM service [`SERVICE`] authenticates `user` with `password` and accepts the
    /// account. `confdir` is `None` for `/etc/pam.d`; tests name their own directory.
    pub fn authenticate(confdir: Option<&CStr>, user: &CStr, password: &CStr) -> bool {
        let conv = Conv { conv: converse, data: password.as_ptr() as *mut c_void };
        let mut handle = ptr::null_mut();
        let confdir = confdir.map_or(ptr::null(), CStr::as_ptr);
        // SAFETY: every pointer outlives the PAM transaction, which ends with pam_end here;
        // `converse` reads `data` as the NUL-terminated password and allocates replies with
        // calloc and strdup, which libpam frees.
        unsafe {
            if pam_start_confdir(SERVICE.as_ptr(), user.as_ptr(), &conv, confdir, &mut handle) != SUCCESS {
                return false;
            }
            let mut rc = pam_authenticate(handle, 0);
            if rc == SUCCESS {
                rc = pam_acct_mgmt(handle, 0);
            }
            pam_end(handle, rc);
            rc == SUCCESS
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Runs the conversation on prompts of these styles; its code and the answers.
        fn ask(styles: &[c_int]) -> (c_int, Vec<Option<String>>) {
            let prompts: Vec<Message> =
                styles.iter().map(|&style| Message { style, text: c"Password: ".as_ptr() }).collect();
            let mut pointers: Vec<*const Message> = prompts.iter().map(|m| m as *const Message).collect();
            let mut out: *mut Response = ptr::null_mut();
            let mut answers = Vec::new();
            // SAFETY: the prompts and the password outlive the call, and the answers are freed
            // here as libpam would free them.
            unsafe {
                let n = styles.len() as c_int;
                let rc = converse(n, pointers.as_mut_ptr(), &mut out, c"secret".as_ptr() as *mut c_void);
                if !out.is_null() {
                    for i in 0..styles.len() {
                        let resp = (*out.add(i)).resp;
                        answers.push((!resp.is_null()).then(|| CStr::from_ptr(resp).to_string_lossy().into_owned()));
                        libc::free(resp as *mut c_void);
                    }
                    libc::free(out as *mut c_void);
                }
                (rc, answers)
            }
        }

        #[test]
        fn the_password_answers_hidden_prompts_only() {
            let secret = Some("secret".to_string());
            assert_eq!(ask(&[PROMPT_ECHO_OFF]), (SUCCESS, vec![secret.clone()]));
            assert_eq!(ask(&[TEXT_INFO, PROMPT_ECHO_OFF, ERROR_MSG]), (SUCCESS, vec![None, secret, None]));
            const PROMPT_ECHO_ON: c_int = 2;
            assert_eq!(ask(&[PROMPT_ECHO_OFF, PROMPT_ECHO_ON]), (CONV_ERR, vec![]), "a visible prompt never gets it");
            assert_eq!(ask(&[]), (CONV_ERR, vec![]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    fn sh(script: &str) -> Ran {
        capture(&["/bin/sh".into(), "-c".into(), script.into()]).unwrap()
    }

    #[test]
    fn output_is_cut_at_64_kib_each_and_marked_truncated() {
        let r = sh("/usr/bin/head -c 65536 /dev/zero | /usr/bin/tr '\\0' a; /usr/bin/head -c 65536 /dev/zero | /usr/bin/tr '\\0' b >&2");
        assert_eq!((r.stdout.len(), r.stderr.len(), r.truncated), (65536, 65536, false));
        assert!(r.stdout.bytes().all(|b| b == b'a') && r.stderr.bytes().all(|b| b == b'b'));
        let r = sh("/usr/bin/head -c 65537 /dev/zero | /usr/bin/tr '\\0' a");
        assert_eq!((r.stdout.len(), r.stderr.len(), r.truncated), (65536, 0, true));
        let r = sh("/usr/bin/head -c 65537 /dev/zero | /usr/bin/tr '\\0' b >&2");
        assert_eq!((r.stdout.len(), r.stderr.len(), r.truncated), (0, 65536, true));
        // Both streams far over the limit at once: read side by side, so neither blocks the other.
        let r = sh("/usr/bin/head -c 4000000 /dev/zero >&2 & /usr/bin/head -c 4000000 /dev/zero; wait; exit 3");
        assert_eq!((r.stdout.len(), r.stderr.len(), r.truncated, r.code), (65536, 65536, true, 3));
        // In UTF-8 bytes: text that U+FFFD made longer is cut again, at a char boundary.
        let r = sh("/usr/bin/head -c 65536 /dev/zero | /usr/bin/tr '\\0' '\\377'");
        assert_eq!((r.stdout.len(), r.stdout.chars().all(|c| c == '\u{FFFD}'), r.truncated), (65535, true, true));
        let r = sh("/usr/bin/head -c 65535 /dev/zero | /usr/bin/tr '\\0' a; printf '\\303\\251'");
        assert_eq!((r.stdout.len(), r.stdout.bytes().all(|b| b == b'a'), r.truncated), (65535, true, true));
    }

    #[test]
    fn a_run_takes_its_output_from_the_files_and_removes_them() {
        let d = tempfile::tempdir().unwrap();
        let (out, err) = (d.path().join("stdout"), d.path().join("stderr"));
        let run = |script: String| run_to_files(&["/bin/sh".into(), "-c".into(), script], d.path()).unwrap();
        // As systemd writes them; the runner's own stderr follows the command's.
        let r =
            run(format!("echo hi > {0}; echo oops > {1}; echo run-failed >&2; exit 4", out.display(), err.display()));
        assert_eq!(
            (r.code, r.stdout.as_str(), r.stderr.as_str(), r.truncated),
            (4, "hi\n", "oops\nrun-failed\n", false)
        );
        assert!(!out.exists() && !err.exists());
        // Left from before (a symlink to a file elsewhere): removed before the run, never followed.
        let elsewhere = d.path().join("elsewhere");
        fs::write(&elsewhere, "keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &out).unwrap();
        let r = run(format!("echo new > {}", out.display()));
        assert_eq!((r.stdout.as_str(), fs::read_to_string(&elsewhere).unwrap().as_str()), ("new\n", "keep"));
        assert!(fs::symlink_metadata(&out).is_err());
        // Made by the command as a symlink, a FIFO, another's file or a second link to a file: not
        // read, not waited on, not cut.
        let r = run(format!("ln -s {} {}; mkfifo {}", elsewhere.display(), out.display(), err.display()));
        assert_eq!((r.stdout.as_str(), r.stderr.as_str()), ("", ""));
        let big = d.path().join("big");
        fs::write(&big, [b'b'; 100_000]).unwrap();
        let chown = if rustix::process::geteuid().is_root() { "/usr/bin/chown 65534" } else { "rm" };
        let r = run(format!(
            "ln {} {o}; echo x > {e}; {chown} {e}; /usr/bin/sleep 0.2",
            big.display(),
            o = out.display(),
            e = err.display()
        ));
        assert_eq!((r.stdout.as_str(), r.stderr.as_str(), fs::metadata(&big).unwrap().len()), ("", "", 100_000));
        // Over the limit: cut and marked; read no further (a sparse terabyte); and kept near the
        // limit while the command still writes, so /run does not fill.
        let r = run(format!("/usr/bin/head -c 65537 /dev/zero | /usr/bin/tr '\\0' a > {}", out.display()));
        assert_eq!((r.stdout.len(), r.truncated), (65536, true));
        fs::File::create(&out).unwrap().set_len(1 << 40).unwrap();
        let start = Instant::now();
        assert_eq!((output(&out).0.len(), start.elapsed() < Duration::from_secs(5)), (65536, true));
        let o = out.display();
        let r = run(format!(
            "for i in $(/usr/bin/seq 40); do /usr/bin/head -c 1000000 /dev/zero >> {o}; /usr/bin/sleep 0.02; done; /usr/bin/stat -c %s {o} >&2"
        ));
        let size: u64 = r.stderr.trim().parse().unwrap();
        assert!(r.truncated && size < 8_000_000, "{size} bytes at the end of 40 MB");
        // No output folder (a helper installed without its unit's RuntimeDirectory=).
        assert!(run_to_files(&["/bin/true".into()], &d.path().join("gone")).is_err());
    }

    #[test]
    fn a_run_gets_no_environment_cwd_root_stdin_null_and_only_fds_0_to_2() {
        assert_eq!(capture(&["/usr/bin/env".into()]).unwrap().stdout, "");
        assert_eq!(sh("pwd").stdout, "/\n");
        assert_eq!(sh("/usr/bin/cat; echo done").stdout, "done\n");
        // Also a descriptor opened without O_CLOEXEC, as another thread or a library might.
        let open = unsafe { libc::dup(2) };
        assert_eq!(sh("/usr/bin/ls /proc/$$/fd").stdout, "0\n1\n2\n");
        unsafe { libc::close(open) };
    }

    #[test]
    fn the_admin_group_is_wheel_else_sudo() {
        let groups = |known: &'static [(&'static str, u32)]| {
            move |name: &CStr| known.iter().find(|(n, _)| name.to_bytes() == n.as_bytes()).map(|(_, gid)| *gid)
        };
        assert_eq!(admin_gid(groups(&[("sudo", 27), ("wheel", 10)])), Some(10));
        assert_eq!(admin_gid(groups(&[("sudo", 27)])), Some(27));
        assert_eq!(admin_gid(groups(&[("adm", 4)])), None);
    }

    #[test]
    fn accounts_and_groups_come_from_the_system() {
        let (name, gid) = account(0).unwrap();
        assert_eq!((name.as_c_str(), gid), (c"root", 0));
        assert!(groups(&name, gid).contains(&0));
        assert_eq!(group_gid(c"root"), Some(0));
        assert_eq!(group_gid(c"bathys-helper-no-such-group"), None);
        assert!(account(4_000_000_000).is_none());
        assert!(!System.is_admin(4_000_000_000));
        assert!(!System.password_ok(4_000_000_000, "x"));
        assert!(!System.password_ok(0, "nul\0inside"));
        // An account that exists, in no administrator group and with no password PAM accepts.
        assert!(account(65534).is_some(), "nobody (65534) exists");
        assert!(!System.is_admin(65534));
        assert!(!System.password_ok(65534, "certainly not nobody's password"));
    }

    #[test]
    fn pam_checks_the_password_then_the_account_with_service_bathysphere_helper() {
        let d = tempfile::tempdir().unwrap();
        let check = d.path().join("check");
        fs::write(&check, "#!/bin/sh\n[ \"$(/usr/bin/tr -d '\\000')\" = 'right horse' ]\n").unwrap();
        fs::set_permissions(&check, fs::Permissions::from_mode(0o755)).unwrap();
        let service = |account: &str| {
            let text = format!(
                "auth required pam_exec.so quiet expose_authtok {}\naccount required {account}\n",
                check.display()
            );
            fs::write(d.path().join("bathysphere-helper"), text).unwrap();
        };
        let confdir = CString::new(d.path().as_os_str().as_bytes()).unwrap();
        service("pam_permit.so");
        assert!(pam::authenticate(Some(&confdir), c"tester", c"right horse"));
        assert!(!pam::authenticate(Some(&confdir), c"tester", c"wrong horse"));
        assert!(!pam::authenticate(Some(&confdir), c"tester", c""));
        service("pam_deny.so");
        assert!(!pam::authenticate(Some(&confdir), c"tester", c"right horse"), "the account must pass too");
    }

    struct Seat(Arc<Mutex<String>>);

    #[zbus::interface(name = "org.freedesktop.login1.Seat")]
    impl Seat {
        #[zbus(property)]
        fn active_session(&self) -> (String, OwnedObjectPath) {
            let id = self.0.lock().unwrap().clone();
            let path = if id.is_empty() { "/".to_string() } else { format!("/org/freedesktop/login1/session/{id}") };
            (id, OwnedObjectPath::try_from(path).unwrap())
        }
    }

    struct FakeSession;

    #[zbus::interface(name = "org.freedesktop.login1.Session")]
    impl FakeSession {
        #[zbus(property)]
        fn user(&self) -> (u32, OwnedObjectPath) {
            (4242, OwnedObjectPath::try_from("/org/freedesktop/login1/user/_4242").unwrap())
        }
        #[zbus(property)]
        fn remote(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn class(&self) -> String {
            "greeter".into()
        }
        #[zbus(property)]
        fn state(&self) -> String {
            "closing".into()
        }
    }

    /// A private session bus, killed on drop.
    struct Bus(std::process::Child);

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn logind_is_asked_for_seat0s_active_session_and_its_properties() {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut daemon) = daemon.map(Bus) else {
            eprintln!("logind_is_asked_for_seat0s_active_session_and_its_properties: skipped: no dbus-daemon");
            return;
        };
        let mut address = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(daemon.0.stdout.take().unwrap()), &mut address)
            .unwrap();
        let address = address.trim().to_string();
        let id = Arc::new(Mutex::new("c2".to_string()));
        let (ready, up) = std::sync::mpsc::channel();
        let (serve_on, seat) = (address.clone(), Seat(id.clone()));
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let _logind = zbus::connection::Builder::address(serve_on.as_str())
                    .unwrap()
                    .name("org.freedesktop.login1")
                    .unwrap()
                    .serve_at("/org/freedesktop/login1/seat/seat0", seat)
                    .unwrap()
                    .serve_at("/org/freedesktop/login1/session/c2", FakeSession)
                    .unwrap()
                    .build()
                    .await
                    .unwrap();
                ready.send(()).unwrap();
                std::future::pending::<()>().await
            })
        });
        up.recv_timeout(Duration::from_secs(20)).unwrap();
        let ask =
            || on_bus(async { seat0(&zbus::connection::Builder::address(address.as_str())?.build().await?).await });
        assert_eq!(
            ask().unwrap(),
            Session { uid: 4242, remote: true, class: "greeter".into(), state: "closing".into() }
        );
        id.lock().unwrap().clear();
        assert!(ask().is_err(), "no active session is an error");
    }

    #[test]
    fn a_logind_that_does_not_answer_is_an_error_after_5_s() {
        let start = Instant::now();
        let err = on_bus(std::future::pending::<zbus::Result<()>>()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= BUS_WITHIN);
        // The system bus path answers too (an error where there is no system bus), never panics.
        let _ = System.seat0();
    }
}
