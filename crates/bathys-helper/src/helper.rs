// SPDX-License-Identifier: GPL-2.0-or-later
//! One connection, one request (SPEC §12): the seat0 check, then `run`, `list` or `forget`.
//!
//! The request is one line of JSON, `{"op": "run"|"list"|"forget", "p": {...}}`, of at most
//! 64 KiB, that must arrive within 5 s. The reply is one line, `{"ok": true, "v": ...}` or
//! `{"ok": false, "e": {"code", "message"}}`, as hostd's own replies (§8.2).

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::files::{
    append_log, check_program, check_root_path, read_approvals, read_log, write_approvals, Approval, Outcome, Record,
    EVERYONE,
};
use crate::system::{Auth, Clock, Logind, Runner, ENV, OUT_DIR, SYSTEMD_RUN};
use crate::types::{unique, Access, ActionType, PROPERTIES};

pub const MAX_REQUEST: usize = 64 * 1024;
pub const READ_WITHIN: Duration = Duration::from_secs(5);
const WRITE_WITHIN: Duration = Duration::from_secs(10);
/// Wrong passwords are remembered this long, and 5 of them refuse approvals this long (§12 Helper).
pub const LOCKOUT: Duration = Duration::from_secs(15 * 60);
const WRONG_MAX: usize = 5;
/// A run that failed after this long was stopped by `RuntimeMaxSec` (§12 Running).
pub const RUNTIME_MAX: Duration = Duration::from_secs(300);
const RUNS_LISTED: usize = 20;

static PLUGIN_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9]+(\.[a-z0-9-]+){2,}$").expect("literal regex"));
static ACTION_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,47}$").expect("literal regex"));

#[derive(Deserialize)]
#[serde(tag = "op", content = "p", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Run(RunRequest),
    List(ListRequest),
    Forget(ForgetRequest),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RunRequest {
    plugin: String,
    // §12 lists `pluginName`, `local` and `title` in the request; the helper has no use for them.
    #[allow(dead_code)]
    plugin_name: String,
    #[allow(dead_code)]
    local: bool,
    /// The SHA-256 the approval prompt showed; it comes with the password. hostd may send it with
    /// every run, so an out-of-date helper is found before the prompt.
    sha256: Option<String>,
    action: String,
    #[allow(dead_code)]
    title: String,
    #[serde(rename = "type")]
    ty: String,
    #[serde(deserialize_with = "unique")]
    params: BTreeMap<String, Value>,
    password: Option<String>,
    /// With the password: the approval is for everyone on this device, not only the user who gives
    /// it (§12 Approval).
    #[serde(default)]
    everyone: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListRequest {
    plugin: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForgetRequest {
    plugin: String,
    action: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn no(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal { code, message: message.into() }
}

fn check_id(re: &Regex, id: &str, what: &str) -> Result<(), Refusal> {
    if id.len() <= 128 && re.is_match(id) {
        Ok(())
    } else {
        Err(no("EINVAL", format!("{what} is not a valid id")))
    }
}

/// The requester as SO_PEERCRED gives it, with `/proc/<pid>/exe` and its unit for the log only:
/// nothing about them is trusted.
pub struct Peer {
    pub pid: i32,
    pub uid: u32,
    pub exe: Option<String>,
    pub unit: Option<String>,
}

impl Peer {
    pub fn of(pid: i32, uid: u32) -> Peer {
        let exe = fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.display().to_string());
        let unit = unit_of(&fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default());
        Peer { pid, uid, exe, unit }
    }
}

/// The systemd unit a `/proc/<pid>/cgroup` text names: the last part of its cgroup v2 path.
fn unit_of(cgroup: &str) -> Option<String> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    path.rsplit('/').next().filter(|u| !u.is_empty()).map(String::from)
}

/// Reads one request line within `within`.
pub fn read_line(stream: &UnixStream, within: Duration) -> Result<Vec<u8>, Refusal> {
    let deadline = Instant::now() + within;
    let (mut line, mut buf) = (Vec::new(), [0u8; 4096]);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(no("EINVAL", "the request did not arrive in time"));
        }
        stream.set_read_timeout(Some(left)).map_err(|e| no("EINTERNAL", e.to_string()))?;
        let n = match (&*stream).read(&mut buf) {
            Ok(0) => return Err(no("EINVAL", "the request ended without a newline")),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(no("EINVAL", e.to_string())),
        };
        let end = buf[..n].iter().position(|&b| b == b'\n');
        line.extend_from_slice(&buf[..end.unwrap_or(n)]);
        if line.len() > MAX_REQUEST {
            return Err(no("EINVAL", "the request is too large"));
        }
        if end.is_some() {
            return Ok(line);
        }
    }
}

/// Writes the reply, giving up when the peer has not taken it all within `within`.
fn write_line(stream: &UnixStream, text: &str, within: Duration) {
    let (deadline, mut rest) = (Instant::now() + within, text.as_bytes());
    while !rest.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_write_timeout(Some(left)).is_err() {
            return;
        }
        match (&*stream).write(rest) {
            Ok(n) if n > 0 => rest = &rest[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => return,
        }
    }
}

pub struct Helper<S> {
    pub sys: S,
    pub types: Vec<ActionType>,
    pub dir: PathBuf,
    pub journal: Box<dyn Write>,
    /// When each remembered wrong password was given.
    wrong: Vec<Instant>,
    locked_until: Option<Instant>,
}

/// The systemd-run command line for `ty` with checked `params` (§12 Running): a transient
/// service that waits and is collected; `--expand-environment=no` so no `$` in a word is
/// expanded; cwd `/`; stdout and stderr to files in [`OUT_DIR`] (not `--pipe`: see
/// [`crate::system::run_to_files`]); the default properties, each as the type relaxes it, then
/// [`OUT_DIR`] out of the run's reach; and `env -i` so the command gets only `PATH` and `LANG`.
pub fn systemd_run(ty: &ActionType, params: &BTreeMap<String, Value>) -> Vec<String> {
    let mut argv: Vec<String> =
        [SYSTEMD_RUN, "--wait", "--collect", "--quiet", "--expand-environment=no", "-p", "WorkingDirectory=/"]
            .map(String::from)
            .to_vec();
    for (name, file) in [("StandardOutput", "stdout"), ("StandardError", "stderr")] {
        argv.push("-p".into());
        argv.push(format!("{name}=append:{OUT_DIR}/{file}"));
    }
    for (name, value) in PROPERTIES {
        argv.push("-p".into());
        argv.push(format!("{name}={}", ty.relaxes.get(name).map_or(value, String::as_str)));
    }
    // After the type's: nothing in the run reaches its output files but its own stdout and stderr,
    // which systemd opens before it builds the run's mount namespace.
    argv.extend(["-p".into(), format!("InaccessiblePaths=-{OUT_DIR}")]);
    argv.extend(["--", ENV, "-i", "PATH=/usr/bin:/usr/sbin", "LANG=C.UTF-8"].map(String::from));
    argv.extend(ty.command(params));
    argv
}

impl<S: Logind + Auth + Clock + Runner> Helper<S> {
    pub fn new(sys: S, types: Vec<ActionType>, dir: PathBuf, journal: Box<dyn Write>) -> Self {
        Helper { sys, types, dir, journal, wrong: Vec::new(), locked_until: None }
    }

    /// Whether the helper may exit when idle: not while it remembers a wrong password or a
    /// lockout, which would end with the process.
    pub fn idle(&mut self) -> bool {
        let now = self.sys.now();
        self.wrong.retain(|t| now.saturating_duration_since(*t) < LOCKOUT);
        self.wrong.is_empty() && self.locked_until.is_none_or(|t| now >= t)
    }

    /// Serves one connection from `peer`: the seat0 check, one request, one reply.
    pub fn answer(&mut self, stream: &UnixStream, peer: &Peer) {
        let reply = self
            .seat0(peer.uid)
            .and_then(|()| read_line(stream, READ_WITHIN))
            .and_then(|line| self.handle(peer, &line));
        let text = match reply {
            Ok(v) => json!({ "ok": true, "v": v }),
            Err(r) => json!({ "ok": false, "e": { "code": r.code, "message": r.message } }),
        };
        write_line(stream, &format!("{text}\n"), WRITE_WITHIN);
    }

    /// §11.7, on every request: the uid on the socket is the `User` of seat0's active session,
    /// which is local, of class `user` and active; never uid 0.
    pub fn seat0(&self, uid: u32) -> Result<(), Refusal> {
        match self.sys.seat0() {
            Ok(s) if uid != 0 && s.uid == uid && !s.remote && s.class == "user" && s.state == "active" => Ok(()),
            _ => Err(no("EBUSY", "session not active")),
        }
    }

    pub fn handle(&mut self, peer: &Peer, line: &[u8]) -> Result<Value, Refusal> {
        match serde_json::from_slice(line).map_err(|e| no("EINVAL", e.to_string()))? {
            Request::Run(r) => self.run(peer, r),
            Request::List(r) => self.list(peer.uid, r),
            Request::Forget(r) => self.forget(peer.uid, r),
        }
    }

    fn run(&mut self, peer: &Peer, r: RunRequest) -> Result<Value, Refusal> {
        check_id(&PLUGIN_ID, &r.plugin, "plugin")?;
        check_id(&ACTION_ID, &r.action, "action")?;
        let start = self.sys.now();
        let mut record = Record {
            at: self.sys.unix_ms(),
            pid: peer.pid,
            uid: peer.uid,
            owner: None,
            exe: peer.exe.clone(),
            unit: peer.unit.clone(),
            plugin: r.plugin.clone(),
            action: r.action.clone(),
            sha256: None,
            password: r.password.is_some(),
            outcome: Outcome::Refused,
            code: None,
            duration_ms: 0,
        };
        let result = self.run_checked(peer.uid, &r, &mut record, start);
        self.log(&mut record, result.as_ref().map_or_else(|(o, _)| *o, |_| Outcome::Ran), start);
        result.map_err(|(_, refusal)| refusal)
    }

    fn run_checked(
        &mut self,
        uid: u32,
        r: &RunRequest,
        record: &mut Record,
        start: Instant,
    ) -> Result<Value, (Outcome, Refusal)> {
        let refused = |code, message: String| (Outcome::Refused, no(code, message));
        let failed = |code, message: String| (Outcome::Failed, no(code, message));
        // hostd checked the type and params at install against its own copy of the types, so a type
        // this copy lacks, or a sha256 from another copy, means this helper is out of date.
        let out_of_date = || refused("ENOTSUP", "the root helper is out of date: sudo bash install-helper.sh".into());
        let ty = self.types.iter().find(|t| t.id == r.ty).cloned().ok_or_else(out_of_date)?;
        let sha256 = ty.sha256(&r.params);
        if r.sha256.as_ref().is_some_and(|s| *s != sha256) {
            return Err(out_of_date());
        }
        ty.check_params(&r.params).map_err(|m| refused("EINVAL", m))?;
        record.sha256 = Some(sha256.clone());
        let mut approvals = read_approvals(&self.dir).map_err(|e| failed("EINTERNAL", e.to_string()))?;
        let me = uid.to_string();
        let held = |owner: &str| {
            let approval = approvals.get(owner).and_then(|p| p.get(&r.plugin)).and_then(|a| a.get(&r.action));
            approval.is_some_and(|a| a.sha256 == sha256)
        };
        let owner = if held(&me) {
            me
        } else if held(EVERYONE) {
            EVERYONE.into()
        } else {
            let Some(password) = &r.password else { return Err(refused("EPERM", "approval needed".into())) };
            if r.sha256.is_none() {
                return Err(refused("EINVAL", "a password comes with the sha256 the prompt showed".into()));
            }
            self.approve(uid, password).map_err(|e| (Outcome::Refused, e))?;
            let approval =
                Approval { sha256, ty: ty.id.clone(), params: r.params.clone(), approved_at: self.sys.unix_ms() };
            let owner: String = if r.everyone { EVERYONE.into() } else { me };
            let actions = approvals.entry(owner.clone()).or_default().entry(r.plugin.clone()).or_default();
            actions.insert(r.action.clone(), approval);
            write_approvals(&self.dir, &approvals).map_err(|e| failed("EINTERNAL", e.to_string()))?;
            record.owner = Some(owner.clone());
            self.log(&mut record.clone(), Outcome::Approved, start);
            owner
        };
        record.owner = Some(owner);
        for (path, access) in &ty.paths {
            let checked = if *access == Access::Exec { check_program(path) } else { check_root_path(path).map(|_| ()) };
            checked.map_err(|m| failed("EPERM", m))?;
        }
        let ran = self.sys.run(&systemd_run(&ty, &r.params)).map_err(|e| failed("EINTERNAL", e.to_string()))?;
        record.code = Some(ran.code);
        if ran.code != 0 && ran.elapsed >= RUNTIME_MAX {
            return Err(failed("ETIMEDOUT", "the action ran for 300 s and was stopped".into()));
        }
        Ok(json!({ "code": ran.code, "stdout": ran.stdout, "stderr": ran.stderr, "truncated": ran.truncated }))
    }

    /// §12 Approval: an administrator, a password that is not empty, no lockout, then PAM.
    fn approve(&mut self, uid: u32, password: &str) -> Result<(), Refusal> {
        if !self.sys.is_admin(uid) {
            return Err(no("ENOTSUP", "only an admin can approve this"));
        }
        if password.is_empty() {
            return Err(no("EINVAL", "the password is empty"));
        }
        let now = self.sys.now();
        self.wrong.retain(|t| now.saturating_duration_since(*t) < LOCKOUT);
        if self.locked_until.is_some_and(|t| now < t) {
            return Err(no("ERATE", "too many wrong passwords; try again in 15 minutes"));
        }
        if !self.sys.password_ok(uid, password) {
            self.wrong.push(now);
            if self.wrong.len() >= WRONG_MAX {
                self.wrong.clear();
                self.locked_until = Some(now + LOCKOUT);
            }
            return Err(no("EPERM", "wrong password"));
        }
        self.wrong.clear();
        Ok(())
    }

    fn log(&mut self, record: &mut Record, outcome: Outcome, start: Instant) {
        record.outcome = outcome;
        record.duration_ms = self.sys.now().saturating_duration_since(start).as_millis() as u64;
        let line = serde_json::to_string(record).unwrap_or_default();
        // A refusal goes to the journal only, so requests nobody approved cannot push runs out.
        if outcome != Outcome::Refused {
            if let Err(e) = append_log(&self.dir, &line) {
                let _ = writeln!(self.journal, "cannot write runs.log: {e}");
            }
        }
        let _ = writeln!(self.journal, "{line}");
    }

    /// `list {plugin?}`: the requester's own approvals and everyone's, each with the last 20 runs it
    /// allowed (records of its owner and SHA-256: approved, ran or failed).
    fn list(&self, uid: u32, r: ListRequest) -> Result<Value, Refusal> {
        if let Some(plugin) = &r.plugin {
            check_id(&PLUGIN_ID, plugin, "plugin")?;
        }
        let approvals = read_approvals(&self.dir).map_err(|e| no("EINTERNAL", e.to_string()))?;
        let log = read_log(&self.dir);
        let mut out = Vec::new();
        for owner in [uid.to_string(), EVERYONE.into()] {
            let plugins = approvals.get(&owner).into_iter().flatten();
            for (plugin, actions) in plugins.filter(|(p, _)| r.plugin.as_ref().is_none_or(|want| want == *p)) {
                for (action, a) in actions {
                    let mut runs: Vec<Value> = log
                        .iter()
                        .filter(|x| x.plugin == *plugin && x.action == *action && x.sha256.as_ref() == Some(&a.sha256))
                        .filter(|x| x.owner.as_ref() == Some(&owner))
                        .map(|x| match x.code {
                            Some(code) => json!({ "at": x.at, "outcome": x.outcome, "code": code }),
                            None => json!({ "at": x.at, "outcome": x.outcome }),
                        })
                        .collect();
                    let runs = runs.split_off(runs.len().saturating_sub(RUNS_LISTED));
                    out.push(json!({
                        "plugin": plugin, "action": action, "everyone": owner == EVERYONE, "sha256": a.sha256, "type": a.ty,
                        "params": a.params, "approvedAt": a.approved_at, "runs": runs,
                    }));
                }
            }
        }
        Ok(Value::Array(out))
    }

    /// `forget {plugin, action?}`: the requester's own approvals and everyone's; needs no password.
    /// The journal says who forgot what.
    fn forget(&mut self, uid: u32, r: ForgetRequest) -> Result<Value, Refusal> {
        check_id(&PLUGIN_ID, &r.plugin, "plugin")?;
        if let Some(action) = &r.action {
            check_id(&ACTION_ID, action, "action")?;
        }
        let mut approvals = read_approvals(&self.dir).map_err(|e| no("EINTERNAL", e.to_string()))?;
        let mut removed = false;
        for owner in [uid.to_string(), EVERYONE.into()] {
            let Some(plugins) = approvals.get_mut(&owner) else { continue };
            removed |= match &r.action {
                None => plugins.remove(&r.plugin).is_some(),
                Some(action) => plugins.get_mut(&r.plugin).and_then(|actions| actions.remove(action)).is_some(),
            };
            plugins.retain(|_, actions| !actions.is_empty());
        }
        approvals.retain(|_, plugins| !plugins.is_empty());
        if removed {
            write_approvals(&self.dir, &approvals).map_err(|e| no("EINTERNAL", e.to_string()))?;
            let forgot = json!({ "at": self.sys.unix_ms(), "uid": uid, "forgot": r.plugin, "action": r.action });
            let _ = writeln!(self.journal, "{forgot}");
        }
        Ok(json!({}))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::system::{Ran, Session};
    use crate::types::tests::{base, list, params, with, BASE};
    use crate::types::{parse, SHIPPED};
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    pub const PLUGIN: &str = "io.github.alice.say";
    const GONE: &str = r#"{"id":"test.gone","description":"Run a program that is not there","params":{},"argv":["/nonexistent/bathys-helper-test"],"paths":{"/nonexistent/bathys-helper-test":"exec"},"relaxes":{},"unblocks":["test"]}"#;
    const DIRECTORY: &str = r#"{"id":"test.dir","description":"Run a directory","params":{},"argv":["/usr/bin"],"paths":{"/usr/bin":"exec"},"relaxes":{},"unblocks":["test"]}"#;
    const TMP: &str = r#"{"id":"test.tmp","description":"Write to /tmp","params":{},"argv":["/usr/bin/env"],"paths":{"/usr/bin/env":"exec","/tmp":"write"},"relaxes":{},"unblocks":["test"]}"#;
    const RIGHT: &str = "right horse";
    const WRONG: &str = "wrong horse";

    pub struct Fake {
        pub session: RefCell<Option<Session>>,
        pub admin: Cell<bool>,
        /// Time since `base`; shared so another thread can move it while the helper serves.
        pub clock: Arc<Mutex<Duration>>,
        base: Instant,
        pub seat0_calls: Cell<u32>,
        pub pam_calls: Cell<u32>,
        pub runs: RefCell<Vec<Vec<String>>>,
        /// What a run gives back; `None` fails it.
        pub ran: RefCell<Option<Ran>>,
    }

    pub fn session(uid: u32) -> Session {
        Session { uid, remote: false, class: "user".into(), state: "active".into() }
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake {
                session: RefCell::new(Some(session(1000))),
                admin: Cell::new(true),
                clock: Arc::default(),
                base: Instant::now(),
                seat0_calls: Cell::new(0),
                pam_calls: Cell::new(0),
                runs: RefCell::new(Vec::new()),
                ran: RefCell::new(Some(Ran {
                    code: 0,
                    stdout: "OUTPUT-MARKER".into(),
                    stderr: "".into(),
                    truncated: false,
                    elapsed: Duration::from_secs(1),
                })),
            }
        }
    }

    impl Fake {
        pub fn pass(&self, d: Duration) {
            *self.clock.lock().unwrap() += d;
        }
    }

    impl Logind for Fake {
        fn seat0(&self) -> io::Result<Session> {
            self.seat0_calls.set(self.seat0_calls.get() + 1);
            self.session.borrow().clone().ok_or_else(|| io::Error::other("no logind"))
        }
    }

    impl Auth for Fake {
        fn is_admin(&self, _uid: u32) -> bool {
            self.admin.get()
        }
        fn password_ok(&self, _uid: u32, password: &str) -> bool {
            self.pam_calls.set(self.pam_calls.get() + 1);
            password == RIGHT
        }
    }

    impl Clock for Fake {
        fn now(&self) -> Instant {
            self.base + *self.clock.lock().unwrap()
        }
        fn unix_ms(&self) -> u64 {
            1_800_000_000_000 + self.clock.lock().unwrap().as_millis() as u64
        }
    }

    impl Runner for Fake {
        fn run(&self, argv: &[String]) -> io::Result<Ran> {
            self.runs.borrow_mut().push(argv.to_vec());
            self.ran.borrow().clone().ok_or_else(|| io::Error::other("systemd-run failed to start"))
        }
    }

    #[derive(Clone, Default)]
    pub struct Journal(Rc<RefCell<Vec<u8>>>);

    impl Write for Journal {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Journal {
        pub fn text(&self) -> String {
            String::from_utf8(self.0.borrow().clone()).unwrap()
        }
    }

    pub struct T {
        pub h: Helper<Fake>,
        pub dir: tempfile::TempDir,
        pub journal: Journal,
    }

    pub fn setup() -> T {
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::default();
        let types = parse(&list(&[BASE, GONE, DIRECTORY, TMP])).unwrap();
        T { h: Helper::new(Fake::default(), types, dir.path().into(), Box::new(journal.clone())), dir, journal }
    }

    fn peer() -> Peer {
        Peer::of(std::process::id() as i32, 1000)
    }

    fn sha(word: &str) -> String {
        base().sha256(&params(&format!(r#"{{"word":"{word}"}}"#)))
    }

    impl T {
        fn send(&mut self, op: &str, p: Value) -> Result<Value, Refusal> {
            self.send_as(1000, op, p)
        }

        fn send_as(&mut self, uid: u32, op: &str, p: Value) -> Result<Value, Refusal> {
            self.h.handle(&Peer::of(std::process::id() as i32, uid), json!({ "op": op, "p": p }).to_string().as_bytes())
        }

        fn request(
            &mut self,
            action: &str,
            ty: &str,
            params: Value,
            password: Option<&str>,
            sha256: Option<String>,
        ) -> Result<Value, Refusal> {
            let mut p = json!({ "plugin": PLUGIN, "pluginName": "Say", "local": true, "action": action, "title": "Say a word", "type": ty, "params": params });
            if let Some(password) = password {
                p["password"] = password.into();
            }
            if let Some(sha256) = sha256 {
                p["sha256"] = sha256.into();
            }
            self.send("run", p)
        }

        /// `say` with `word`, and a password with the SHA-256 the prompt showed.
        fn say(&mut self, word: &str, password: Option<&str>) -> Result<Value, Refusal> {
            self.request("say", "test.say", json!({ "word": word }), password, password.map(|_| sha(word)))
        }

        fn log(&self) -> Vec<Record> {
            read_log(self.dir.path())
        }
    }

    fn code(r: Result<Value, Refusal>) -> &'static str {
        r.map_or_else(|e| e.code, |_| "ok")
    }

    pub fn wrong_passwords(t: &mut T, n: usize) {
        for _ in 0..n {
            assert_eq!(code(t.say("hello", Some(WRONG))), "EPERM");
        }
    }

    #[test]
    fn a_run_without_an_approval_asks_for_one_and_runs_nothing() {
        let mut t = setup();
        assert_eq!(t.say("hello", None), Err(no("EPERM", "approval needed")));
        assert!(t.h.sys.runs.borrow().is_empty());
        assert!(t.log().is_empty(), "a refusal goes to the journal only");
        let refusal: Record = serde_json::from_str(t.journal.text().trim()).unwrap();
        assert_eq!(
            (refusal.outcome, refusal.sha256, refusal.password, refusal.owner),
            (Outcome::Refused, Some(sha("hello")), false, None)
        );
    }

    #[test]
    fn an_admins_right_password_stores_the_approval_then_runs_and_later_runs_need_none() {
        let mut t = setup();
        let out = t.say("hello", Some(RIGHT)).unwrap();
        assert_eq!(out, json!({ "code": 0, "stdout": "OUTPUT-MARKER", "stderr": "", "truncated": false }));
        assert_eq!(*t.h.sys.runs.borrow(), [systemd_run(&base(), &params(r#"{"word":"hello"}"#))]);
        let stored = &read_approvals(t.dir.path()).unwrap()["1000"][PLUGIN]["say"];
        assert_eq!(
            *stored,
            Approval {
                sha256: sha("hello"),
                ty: "test.say".into(),
                params: params(r#"{"word":"hello"}"#),
                approved_at: 1_800_000_000_000
            }
        );
        assert_eq!(
            t.log().iter().map(|r| (r.outcome, r.code)).collect::<Vec<_>>(),
            [(Outcome::Approved, None), (Outcome::Ran, Some(0))]
        );
        assert_eq!(code(t.say("hello", None)), "ok");
        assert_eq!((t.h.sys.pam_calls.get(), t.h.sys.runs.borrow().len()), (1, 2));
    }

    #[test]
    fn only_an_admin_can_approve() {
        let mut t = setup();
        t.h.sys.admin.set(false);
        assert_eq!(t.say("hello", Some(RIGHT)), Err(no("ENOTSUP", "only an admin can approve this")));
        assert_eq!(t.h.sys.pam_calls.get(), 0);
        assert!(read_approvals(t.dir.path()).unwrap().is_empty());
    }

    #[test]
    fn an_empty_password_is_refused_before_pam() {
        let mut t = setup();
        assert_eq!(code(t.say("hello", Some(""))), "EINVAL");
        assert_eq!(t.h.sys.pam_calls.get(), 0);
    }

    #[test]
    fn a_password_comes_with_the_sha256_of_the_action_the_prompt_showed() {
        let mut t = setup();
        let hello = json!({ "word": "hello" });
        assert_eq!(code(t.request("say", "test.say", hello.clone(), Some(RIGHT), None)), "EINVAL");
        assert_eq!(code(t.request("say", "test.say", hello.clone(), Some(RIGHT), Some(sha("bye")))), "ENOTSUP");
        assert_eq!(t.h.sys.pam_calls.get(), 0);
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
        assert_eq!(
            code(t.request("say", "test.say", hello, None, Some(sha("bye")))),
            "ENOTSUP",
            "an approved run names the same action too"
        );
    }

    #[test]
    fn a_type_or_a_sha256_the_helper_does_not_have_means_it_is_out_of_date() {
        let mut t = setup();
        let out_of_date = Err(no("ENOTSUP", "the root helper is out of date: sudo bash install-helper.sh"));
        assert_eq!(t.request("say", "test.shout", json!({ "word": "hello" }), None, None), out_of_date);
        // The sha256 of a newer test.say, also for a word only the newer one allows.
        let newer = parse(&list(&[&with("params", r#"{"word":{"enum":["hello","bye","hullo"]}}"#)])).unwrap().remove(0);
        for word in ["hello", "hullo"] {
            let p = params(&format!(r#"{{"word":"{word}"}}"#));
            assert_eq!(t.request("say", "test.say", json!(p), Some(RIGHT), Some(newer.sha256(&p))), out_of_date);
        }
        assert_eq!((t.h.sys.pam_calls.get(), t.h.sys.runs.borrow().len()), (0, 0));
    }

    #[test]
    fn a_wrong_password_approves_and_runs_nothing() {
        let mut t = setup();
        assert_eq!(t.say("hello", Some(WRONG)), Err(no("EPERM", "wrong password")));
        assert_eq!(t.h.sys.pam_calls.get(), 1);
        assert!(read_approvals(t.dir.path()).unwrap().is_empty());
        assert!(t.h.sys.runs.borrow().is_empty());
    }

    #[test]
    fn five_wrong_passwords_refuse_approvals_for_15_minutes() {
        let mut t = setup();
        for _ in 0..5 {
            assert_eq!(code(t.say("hello", Some(WRONG))), "EPERM");
            t.h.sys.pass(Duration::from_secs(10));
        }
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ERATE");
        t.h.sys.pass(LOCKOUT - Duration::from_secs(11));
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ERATE");
        assert_eq!(t.h.sys.pam_calls.get(), 5, "no password is checked while locked out");
        t.h.sys.pass(Duration::from_secs(1));
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
    }

    #[test]
    fn wrong_passwords_are_forgotten_after_15_minutes() {
        let mut t = setup();
        for _ in 0..4 {
            assert_eq!(code(t.say("hello", Some(WRONG))), "EPERM");
        }
        t.h.sys.pass(LOCKOUT);
        assert_eq!(code(t.say("hello", Some(WRONG))), "EPERM");
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
    }

    #[test]
    fn a_right_password_clears_the_wrong_ones() {
        let mut t = setup();
        for word in ["hello", "bye"] {
            for _ in 0..4 {
                assert_eq!(code(t.say(word, Some(WRONG))), "EPERM");
            }
            assert_eq!(code(t.say(word, Some(RIGHT))), "ok", "{word}");
        }
    }

    #[test]
    fn the_helper_stays_while_it_remembers_a_wrong_password_or_a_lockout() {
        let mut t = setup();
        assert!(t.h.idle());
        assert_eq!(code(t.say("hello", Some(WRONG))), "EPERM");
        assert!(!t.h.idle());
        t.h.sys.pass(LOCKOUT);
        assert!(t.h.idle());
        for _ in 0..5 {
            assert_eq!(code(t.say("hello", Some(WRONG))), "EPERM");
        }
        t.h.sys.pass(LOCKOUT - Duration::from_secs(1));
        assert!(!t.h.idle(), "locked out");
        t.h.sys.pass(Duration::from_secs(1));
        assert!(t.h.idle());
    }

    #[test]
    fn a_changed_type_or_changed_params_need_a_new_approval() {
        let mut t = setup();
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
        assert_eq!(code(t.say("bye", None)), "EPERM");
        t.h.types = parse(&list(&[&with("description", r#""Shout {word}""#)])).unwrap();
        assert_eq!(code(t.request("say", "test.say", json!({ "word": "hello" }), None, None)), "EPERM");
    }

    #[test]
    fn forget_removes_approvals_without_a_password() {
        let mut t = setup();
        let hello = json!({ "word": "hello" });
        for action in ["say", "say-again"] {
            assert_eq!(code(t.request(action, "test.say", hello.clone(), Some(RIGHT), Some(sha("hello")))), "ok");
        }
        t.h.sys.admin.set(false);
        assert_eq!(t.send("forget", json!({ "plugin": PLUGIN, "action": "say" })), Ok(json!({})));
        assert_eq!(code(t.request("say", "test.say", hello.clone(), None, None)), "EPERM");
        assert_eq!(code(t.request("say-again", "test.say", hello.clone(), None, None)), "ok");
        assert_eq!(t.send("forget", json!({ "plugin": PLUGIN })), Ok(json!({})));
        assert_eq!(code(t.request("say-again", "test.say", hello, None, None)), "EPERM");
        assert!(read_approvals(t.dir.path()).unwrap().is_empty());
        assert_eq!(t.send("forget", json!({ "plugin": "io.github.bob.other", "action": "x" })), Ok(json!({})));
        assert_eq!(t.h.sys.pam_calls.get(), 2);
    }

    /// A run of `say` with the word hello; with a password, the approval is for everyone or not.
    fn hello(action: &str, password: Option<&str>, everyone: bool) -> Value {
        let mut p = json!({ "plugin": PLUGIN, "pluginName": "Say", "local": true, "action": action, "title": "Say", "type": "test.say", "params": { "word": "hello" }, "everyone": everyone });
        if let Some(password) = password {
            p["password"] = password.into();
            p["sha256"] = sha("hello").into();
        }
        p
    }

    #[test]
    fn an_approval_is_for_the_user_who_gives_it_unless_they_choose_everyone() {
        let mut t = setup();
        assert_eq!(code(t.send("run", hello("say", Some(RIGHT), false))), "ok");
        assert_eq!(code(t.send("run", hello("say-all", Some(RIGHT), true))), "ok");
        let stored = read_approvals(t.dir.path()).unwrap();
        assert_eq!(stored.keys().collect::<Vec<_>>(), ["1000", "everyone"]);
        assert_eq!(stored["1000"][PLUGIN].keys().collect::<Vec<_>>(), ["say"]);
        assert_eq!(stored["everyone"][PLUGIN].keys().collect::<Vec<_>>(), ["say-all"]);
        // Another user, now seat0's active one, needs an approval of their own for say only, and
        // everyone's approval covers only the params it was given for.
        assert_eq!(t.send_as(1001, "run", hello("say", None, false)), Err(no("EPERM", "approval needed")));
        assert_eq!(code(t.send_as(1001, "run", hello("say-all", None, false))), "ok");
        let mut bye = hello("say-all", None, false);
        bye["params"]["word"] = "bye".into();
        assert_eq!(t.send_as(1001, "run", bye), Err(no("EPERM", "approval needed")));
        assert_eq!(code(t.send("run", hello("say", None, false))), "ok");
        assert_eq!(t.h.sys.pam_calls.get(), 2);
        let who: Vec<(u32, String)> = t.log().iter().map(|r| (r.uid, r.owner.clone().unwrap())).collect();
        let by = |uid, owner: &str| (uid, owner.to_string());
        let mine = [by(1000, "1000"), by(1000, "1000"), by(1000, "everyone"), by(1000, "everyone")];
        assert_eq!(who, [&mine[..], &[by(1001, "everyone"), by(1000, "1000")]].concat());
    }

    #[test]
    fn list_gives_the_users_own_approvals_and_everyones_each_with_the_runs_it_allowed() {
        let mut t = setup();
        assert_eq!(code(t.send("run", hello("say", Some(RIGHT), false))), "ok");
        assert_eq!(code(t.send("run", hello("say-all", Some(RIGHT), true))), "ok");
        assert_eq!(code(t.send_as(1001, "run", hello("say", Some(RIGHT), false))), "ok");
        assert_eq!(code(t.send_as(1001, "run", hello("say-all", None, false))), "ok");
        // 1002 approves for everyone the very action 1000 and 1001 hold for themselves.
        assert_eq!(code(t.send_as(1002, "run", hello("say", Some(RIGHT), true))), "ok");
        let listed = |v: Value| {
            let entries = v.as_array().unwrap().clone();
            let outcomes = |e: &Value| e["runs"].as_array().unwrap().iter().map(|r| r["outcome"].clone()).collect();
            entries.iter().map(|e| (e["action"].clone(), e["everyone"].clone(), outcomes(e))).collect::<Vec<_>>()
        };
        let entry = |action: &str, everyone: bool, runs: &[&str]| -> (Value, Value, Vec<Value>) {
            (action.into(), everyone.into(), runs.iter().map(|r| json!(r)).collect())
        };
        let everyones =
            vec![entry("say", true, &["approved", "ran"]), entry("say-all", true, &["approved", "ran", "ran"])];
        let mine = [vec![entry("say", false, &["approved", "ran"])], everyones.clone()].concat();
        assert_eq!(listed(t.send("list", json!({})).unwrap()), mine, "each approval lists only the runs it allowed");
        assert_eq!(listed(t.send_as(1003, "list", json!({})).unwrap()), everyones);
        assert_eq!(t.send_as(1003, "list", json!({ "plugin": "io.github.bob.other" })), Ok(json!([])));
    }

    #[test]
    fn forget_removes_the_users_own_approvals_and_everyones_and_the_journal_says_so() {
        let mut t = setup();
        assert_eq!(code(t.send("run", hello("say", Some(RIGHT), false))), "ok");
        assert_eq!(code(t.send("run", hello("say-all", Some(RIGHT), true))), "ok");
        assert_eq!(code(t.send_as(1001, "run", hello("say", Some(RIGHT), false))), "ok");
        let owners = |t: &T| read_approvals(t.dir.path()).unwrap().keys().cloned().collect::<Vec<_>>();
        // Only 1001's own say goes: everyone's holds no say, and 1000's own is not 1001's.
        assert_eq!(t.send_as(1001, "forget", json!({ "plugin": PLUGIN, "action": "say" })), Ok(json!({})));
        assert_eq!(owners(&t), ["1000", "everyone"]);
        let forgot: Value = serde_json::from_str(t.journal.text().lines().last().unwrap()).unwrap();
        assert_eq!(
            (&forgot["uid"], &forgot["forgot"], &forgot["action"]),
            (&json!(1001), &json!(PLUGIN), &json!("say"))
        );
        assert_eq!(t.send_as(1001, "forget", json!({ "plugin": PLUGIN })), Ok(json!({})));
        assert_eq!(owners(&t), ["1000"], "everyone's went too; 1000's own stays");
        assert_eq!(code(t.send("run", hello("say", None, false))), "ok");
    }

    #[test]
    fn list_gives_each_approval_with_its_last_20_runs() {
        let mut t = setup();
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
        for _ in 0..24 {
            t.h.sys.pass(Duration::from_secs(1));
            assert_eq!(code(t.say("hello", None)), "ok");
        }
        assert_eq!(
            code(t.request("say", "test.say", json!({ "word": "hello" }), Some(RIGHT), Some(sha("hello")))),
            "ok"
        );
        let other = "io.github.bob.other";
        let p = json!({ "plugin": other, "pluginName": "Other", "local": false, "action": "say", "title": "Say", "type": "test.say", "params": { "word": "bye" }, "password": RIGHT, "sha256": sha("bye") });
        assert_eq!(code(t.send("run", p)), "ok");
        let all = t.send("list", json!({})).unwrap();
        assert_eq!(all.as_array().unwrap().len(), 2);
        let mine = t.send("list", json!({ "plugin": PLUGIN })).unwrap();
        let entry = &mine.as_array().unwrap()[0];
        assert_eq!(
            (entry["plugin"].as_str(), entry["action"].as_str(), entry["type"].as_str()),
            (Some(PLUGIN), Some("say"), Some("test.say"))
        );
        assert_eq!(
            (entry["sha256"].as_str(), &entry["params"], &entry["approvedAt"]),
            (Some(sha("hello").as_str()), &json!({ "word": "hello" }), &json!(1_800_000_000_000u64))
        );
        let runs = entry["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 20);
        assert_eq!(runs[19], json!({ "at": 1_800_000_024_000u64, "outcome": "ran", "code": 0 }));
        assert!(runs.iter().all(|r| r["outcome"] == "ran"), "the first approval is not among the last 20");
        assert_eq!(t.send("list", json!({ "plugin": "io.github.carol.none" })), Ok(json!([])));
    }

    #[test]
    fn refusals_go_to_the_journal_only_and_list_leaves_out_other_sha256s() {
        let mut t = setup();
        assert_eq!(code(t.say("hello", None)), "EPERM");
        assert_eq!(code(t.say("bye", Some(RIGHT))), "ok");
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
        for _ in 0..20 {
            let bogus = t.request("say", "test.say", json!({ "word": "hello" }), None, Some(sha("bye")));
            assert_eq!(code(bogus), "ENOTSUP");
        }
        let outcomes: Vec<Outcome> = t.log().iter().map(|r| r.outcome).collect();
        assert_eq!(outcomes, [Outcome::Approved, Outcome::Ran, Outcome::Approved, Outcome::Ran]);
        assert_eq!(t.journal.text().lines().count(), 25, "the journal has every request");
        let all = t.send("list", json!({})).unwrap();
        let runs: Vec<&str> =
            all[0]["runs"].as_array().unwrap().iter().map(|r| r["outcome"].as_str().unwrap()).collect();
        assert_eq!(runs, ["approved", "ran"], "nothing of bye's sha256");
    }

    #[test]
    fn a_failed_path_check_runs_nothing() {
        let mut t = setup();
        for (ty, why) in [
            (GONE, "/nonexistent/bathys-helper-test: No such file"),
            (DIRECTORY, "/usr/bin: not a regular file"),
            (TMP, "/tmp: writable by group or others"),
        ] {
            let ty = parse(&list(&[ty])).unwrap().remove(0);
            let r = t.request("go", &ty.id, json!({}), Some(RIGHT), Some(ty.sha256(&BTreeMap::new())));
            assert!(matches!(&r, Err(Refusal { code: "EPERM", message }) if message.starts_with(why)), "{r:?}");
            assert_eq!(t.log().last().unwrap().outcome, Outcome::Failed);
        }
        assert!(t.h.sys.runs.borrow().is_empty());
    }

    #[test]
    fn a_reply_nobody_reads_is_given_up_after_10_s() {
        let mut t = setup();
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
        // Each U+0001 is six bytes in the reply: far more than the socket holds.
        let big = "\u{1}".repeat(crate::system::OUTPUT_MAX);
        *t.h.sys.ran.borrow_mut() = Some(Ran { stdout: big.clone(), stderr: big, ..Ran::default() });
        let (mine, theirs) = UnixStream::pair().unwrap();
        let p = json!({ "plugin": PLUGIN, "pluginName": "Say", "local": true, "action": "say", "title": "Say", "type": "test.say", "params": { "word": "hello" } });
        (&theirs).write_all(format!("{}\n", json!({ "op": "run", "p": p })).as_bytes()).unwrap();
        let start = Instant::now();
        t.h.answer(&mine, &peer());
        let took = start.elapsed();
        assert!(took >= WRITE_WITHIN && took < WRITE_WITHIN + Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn the_logged_unit_is_the_last_part_of_the_cgroup_v2_path() {
        let hostd = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/bathysphere-hostd.service\n";
        assert_eq!(unit_of(hostd).as_deref(), Some("bathysphere-hostd.service"));
        assert_eq!(unit_of("12:pids:/user.slice\n0::/\n"), None);
        assert_eq!(unit_of("12:pids:/user.slice\n"), None, "cgroup v1 only");
    }

    #[test]
    fn a_run_stopped_by_runtime_max_sec_is_etimedout() {
        let mut t = setup();
        let ran = |code, secs| Some(Ran { code, elapsed: Duration::from_secs(secs), ..Ran::default() });
        *t.h.sys.ran.borrow_mut() = ran(1, 300);
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ETIMEDOUT");
        assert_eq!((t.log().last().unwrap().outcome, t.log().last().unwrap().code), (Outcome::Failed, Some(1)));
        *t.h.sys.ran.borrow_mut() = ran(1, 299);
        assert_eq!(t.say("hello", None).unwrap()["code"], 1);
        *t.h.sys.ran.borrow_mut() = ran(0, 300);
        assert_eq!(t.say("hello", None).unwrap()["code"], 0);
        *t.h.sys.ran.borrow_mut() = None;
        assert_eq!(code(t.say("hello", None)), "EINTERNAL");
        assert_eq!(t.log().last().unwrap().outcome, Outcome::Failed);
    }

    #[test]
    fn the_log_has_exactly_the_fields_and_never_the_password_or_the_output() {
        let mut t = setup();
        assert_eq!(code(t.say("hello", Some(WRONG))), "EPERM");
        assert_eq!(code(t.say("hello", Some(RIGHT))), "ok");
        assert_eq!(code(t.say("nope", None)), "EINVAL");
        let (journal, file) = (t.journal.text(), fs::read_to_string(t.dir.path().join("runs.log")).unwrap());
        let kept: Vec<&str> = journal.lines().filter(|l| !l.contains(r#""outcome":"refused""#)).collect();
        assert_eq!(file.lines().collect::<Vec<_>>(), kept, "runs.log has the journal's lines but refusals");
        let fields: BTreeSet<&str> = [
            "at",
            "pid",
            "uid",
            "owner",
            "exe",
            "unit",
            "plugin",
            "action",
            "sha256",
            "password",
            "outcome",
            "code",
            "durationMs",
        ]
        .into();
        for line in journal.lines() {
            let record: serde_json::Map<String, Value> = serde_json::from_str(line).unwrap();
            assert_eq!(record.keys().map(String::as_str).collect::<BTreeSet<_>>(), fields, "{line}");
        }
        for secret in [RIGHT, WRONG, "OUTPUT-MARKER"] {
            assert!(!journal.contains(secret), "{secret} in {journal}");
        }
        let log: Vec<Record> = journal.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(
            log.iter().map(|r| (r.outcome, r.password)).collect::<Vec<_>>(),
            [(Outcome::Refused, true), (Outcome::Approved, true), (Outcome::Ran, true), (Outcome::Refused, false)]
        );
        assert_eq!(
            (log[0].pid, log[0].exe.clone()),
            (std::process::id() as i32, Some(std::env::current_exe().unwrap().display().to_string()))
        );
        assert_eq!(log[3].sha256, None, "a refused type or params has no SHA-256");
    }

    #[test]
    fn bad_requests_are_refused() {
        let mut t = setup();
        let run = |extra: (&str, Value)| {
            let mut p = json!({ "plugin": PLUGIN, "pluginName": "Say", "local": false, "action": "say", "title": "Say", "type": "test.say", "params": { "word": "hello" } });
            p[extra.0] = extra.1;
            p
        };
        for line in [
            "not json".to_string(),
            json!({ "op": "reboot", "p": {} }).to_string(),
            json!({ "op": "list", "p": {}, "id": 1 }).to_string(),
            json!({ "op": "list", "p": { "everything": true } }).to_string(),
            json!({ "op": "list", "p": { "plugin": "Not.An.Id" } }).to_string(),
            json!({ "op": "forget", "p": { "plugin": PLUGIN, "action": "No Id" } }).to_string(),
            json!({ "op": "forget", "p": {} }).to_string(),
            json!({ "op": "run", "p": run(("extra", json!(1))) }).to_string(),
            json!({ "op": "run", "p": run(("plugin", json!("alice"))) }).to_string(),
            json!({ "op": "run", "p": run(("action", json!("-say"))) }).to_string(),
            json!({ "op": "run", "p": run(("params", json!({ "word": "hullo" }))) }).to_string(),
            json!({ "op": "run", "p": run(("local", json!("yes"))) }).to_string(),
            r#"{"op":"run","p":{"plugin":"io.github.alice.say","pluginName":"Say","local":false,"action":"say","title":"Say","type":"test.say","params":{"word":"hello","word":"bye"}}}"#.to_string(),
        ] {
            assert_eq!(code(t.h.handle(&peer(), line.as_bytes())), "EINVAL", "{line}");
        }
        assert!(t.h.sys.runs.borrow().is_empty());
    }

    #[test]
    fn seat0s_active_local_user_session_is_the_only_one_answered() {
        let t = setup();
        let check = |s: Option<Session>, uid| {
            *t.h.sys.session.borrow_mut() = s;
            t.h.seat0(uid)
        };
        assert_eq!(check(Some(session(1000)), 1000), Ok(()));
        let refused = Err(no("EBUSY", "session not active"));
        assert_eq!(check(Some(session(0)), 0), refused, "uid 0");
        assert_eq!(check(Some(session(1000)), 1001), refused, "another uid");
        assert_eq!(check(Some(Session { remote: true, ..session(1000) }), 1000), refused, "remote");
        assert_eq!(check(Some(Session { class: "greeter".into(), ..session(1000) }), 1000), refused, "greeter");
        assert_eq!(check(Some(Session { state: "online".into(), ..session(1000) }), 1000), refused, "online");
        assert_eq!(check(None, 1000), refused, "no answer from logind");
    }

    #[test]
    fn every_request_is_checked_before_it_is_read() {
        let mut t = setup();
        for n in 1..=2 {
            let (mine, theirs) = UnixStream::pair().unwrap();
            (&theirs).write_all(b"{\"op\":\"list\",\"p\":{}}\n").unwrap();
            t.h.answer(&mine, &peer());
            let mut reply = String::new();
            drop(mine);
            (&theirs).read_to_string(&mut reply).unwrap();
            assert_eq!(reply, "{\"ok\":true,\"v\":[]}\n");
            assert_eq!(t.h.sys.seat0_calls.get(), n);
        }
        *t.h.sys.session.borrow_mut() = None;
        let (mine, theirs) = UnixStream::pair().unwrap();
        let start = Instant::now();
        t.h.answer(&mine, &peer());
        assert!(start.elapsed() < Duration::from_secs(1), "refused without waiting for the request");
        drop(mine);
        let mut reply = String::new();
        (&theirs).read_to_string(&mut reply).unwrap();
        assert_eq!(reply, "{\"e\":{\"code\":\"EBUSY\",\"message\":\"session not active\"},\"ok\":false}\n");
    }

    #[test]
    fn a_request_is_one_line_of_at_most_64_kib_within_the_deadline() {
        let within = Duration::from_millis(300);
        let (mine, theirs) = UnixStream::pair().unwrap();
        (&theirs).write_all(b"{}\nmore").unwrap();
        assert_eq!(read_line(&mine, within), Ok(b"{}".to_vec()));
        let (mine, theirs) = UnixStream::pair().unwrap();
        (&theirs).write_all(&vec![b' '; MAX_REQUEST + 1]).unwrap();
        assert_eq!(read_line(&mine, within).unwrap_err().message, "the request is too large");
        let (mine, theirs) = UnixStream::pair().unwrap();
        (&theirs).write_all(b"{}").unwrap();
        drop(theirs);
        assert_eq!(read_line(&mine, within).unwrap_err().message, "the request ended without a newline");
        // A byte now and then does not keep the deadline away.
        let (mine, theirs) = UnixStream::pair().unwrap();
        let drip = std::thread::spawn(move || {
            for _ in 0..20 {
                let _ = (&theirs).write_all(b" ");
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let start = Instant::now();
        assert_eq!(read_line(&mine, within).unwrap_err().message, "the request did not arrive in time");
        assert!(start.elapsed() < Duration::from_millis(600));
        drip.join().unwrap();
    }

    #[test]
    fn the_systemd_run_command_line_of_each_shipped_type() {
        let prefix = [
            SYSTEMD_RUN,
            "--wait",
            "--collect",
            "--quiet",
            "--expand-environment=no",
            "-p",
            "WorkingDirectory=/",
            "-p",
            "StandardOutput=append:/run/bathysphere-helper/stdout",
            "-p",
            "StandardError=append:/run/bathysphere-helper/stderr",
            "-p",
            "ProtectHome=yes",
            "-p",
            "PrivateTmp=yes",
            "-p",
            "PrivateNetwork=yes",
            "-p",
            "InaccessiblePaths=-/run/media -/media -/mnt -/dev/shm",
            "-p",
            "NoNewPrivileges=yes",
            "-p",
            "RestrictSUIDSGID=yes",
            "-p",
            "ProtectKernelModules=yes",
            "-p",
            "ProtectKernelTunables=yes",
            "-p",
            "RuntimeMaxSec=300",
            "-p",
            "InaccessiblePaths=-/run/bathysphere-helper",
            "--",
            ENV,
            "-i",
            "PATH=/usr/bin:/usr/sbin",
            "LANG=C.UTF-8",
        ];
        let tails: [(&str, &str, &[&str]); 2] = [
            ("time.ntp-on", "{}", &["/usr/bin/timedatectl", "set-ntp", "true"]),
            ("time.ntp-off", "{}", &["/usr/bin/timedatectl", "set-ntp", "false"]),
        ];
        let types = parse(SHIPPED).unwrap();
        for (id, p, tail) in tails {
            let ty = types.iter().find(|t| t.id == id).unwrap();
            ty.check_params(&params(p)).unwrap();
            let want: Vec<&str> = prefix.iter().chain(tail).copied().collect();
            assert_eq!(systemd_run(ty, &params(p)), want, "{id}");
        }
        let relaxed = parse(&list(&[&with("relaxes", r#"{"PrivateNetwork":"no"}"#)])).unwrap().remove(0);
        let argv = systemd_run(&relaxed, &params(r#"{"word":"hello"}"#));
        assert!(argv.contains(&"PrivateNetwork=no".to_string()) && !argv.contains(&"PrivateNetwork=yes".to_string()));
        assert_eq!(argv.len(), prefix.len() + 2, "a relaxation replaces a property and adds none");
    }

    #[test]
    fn a_real_run_has_only_path_and_lang_cwd_root_and_stdin_null() {
        if !rustix::process::geteuid().is_root() || !std::path::Path::new("/run/systemd/system").exists() {
            eprintln!(
                "a_real_run_has_only_path_and_lang_cwd_root_and_stdin_null: skipped: needs root and systemd as PID 1"
            );
            return;
        }
        // The helper's unit makes it (RuntimeDirectory=); made here only when missing, and removed after.
        let made =
            std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(OUT_DIR).is_ok();
        let ty = |argv: &str| {
            parse(&list(&[&format!(r#"{{"id":"test.real","description":"Test","params":{{}},"argv":{argv},"paths":{{"/usr/bin/env":"exec","/usr/bin/sh":"exec"}},"relaxes":{{}},"unblocks":["test"]}}"#)])).unwrap().remove(0)
        };
        let ran = crate::system::System.run(&systemd_run(&ty(r#"["/usr/bin/env"]"#), &BTreeMap::new())).unwrap();
        assert_eq!((ran.code, ran.stdout.as_str()), (0, "PATH=/usr/bin:/usr/sbin\nLANG=C.UTF-8\n"));
        let ran = crate::system::System
            .run(&systemd_run(&ty(r#"["/usr/bin/sh","-c","pwd; cat; ls /proc/self/fd"]"#), &BTreeMap::new()))
            .unwrap();
        assert_eq!(ran.stdout, "/\n0\n1\n2\n3\n");
        if made {
            let _ = std::fs::remove_dir(OUT_DIR);
        }
    }
}
