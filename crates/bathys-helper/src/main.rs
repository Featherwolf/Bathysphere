// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-helper`, Bathysphere's root helper (SPEC §12): started by `bathysphere-helper.socket`
//! (`/run/bathysphere-helper.sock`, `Accept=no`), it serves one request at a time for the user
//! of seat0's active session and exits after 60 s idle. It runs only reviewed action types
//! (`action-types.json`) that an administrator approved, each as a transient system service.

mod helper;
mod system;

use bathys_helper::{files, types};

use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::process::ExitCode;
use std::time::Duration;

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::io::{fcntl_setfd, Errno, FdFlags};

use crate::helper::{Helper, Peer};
use crate::system::{Auth, Clock, Logind, Runner, System};

const IDLE: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bathys-helper: {e}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<(), String> {
    let (pid, fds) = (std::env::var("LISTEN_PID").ok(), std::env::var("LISTEN_FDS").ok());
    if !activated(pid.as_deref(), fds.as_deref(), std::process::id()) {
        return Err("start bathysphere-helper.socket instead of running this program".into());
    }
    // SAFETY: LISTEN_PID is this process and LISTEN_FDS is 1, so systemd passed its one listening
    // socket as fd 3 (sd_listen_fds(3)), and nothing else in this process owns that fd.
    let listener = listener(unsafe { OwnedFd::from_raw_fd(3) }).map_err(|e| e.to_string())?;
    let types = types::parse(types::SHIPPED)?;
    files::check_root_path(files::DIR)?;
    let mut helper = Helper::new(System, types, files::DIR.into(), Box::new(io::stderr()));
    serve(&listener, &mut helper, IDLE).map_err(|e| e.to_string())
}

/// Whether systemd passed exactly one socket to this process (sd_listen_fds(3)).
fn activated(listen_pid: Option<&str>, listen_fds: Option<&str>, me: u32) -> bool {
    listen_pid == Some(me.to_string().as_str()) && listen_fds == Some("1")
}

/// The socket systemd passed, closed in every program the helper starts.
fn listener(fd: OwnedFd) -> io::Result<UnixListener> {
    fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
    Ok(UnixListener::from(fd))
}

/// Accepts one connection at a time until no connection came for `idle` and the helper
/// remembers no wrong password.
fn serve<S: Logind + Auth + Clock + Runner>(
    listener: &UnixListener,
    helper: &mut Helper<S>,
    idle: Duration,
) -> io::Result<()> {
    let timeout = Timespec { tv_sec: idle.as_secs() as i64, tv_nsec: idle.subsec_nanos().into() };
    loop {
        match poll(&mut [PollFd::new(listener, PollFlags::IN)], Some(&timeout)) {
            Ok(0) if helper.idle() => return Ok(()),
            Ok(0) | Err(Errno::INTR) => {}
            Ok(_) => match listener.accept() {
                Ok((stream, _)) => match rustix::net::sockopt::socket_peercred(&stream) {
                    Ok(cred) => helper.answer(&stream, &Peer::of(cred.pid.as_raw_pid(), cred.uid.as_raw())),
                    Err(e) => eprintln!("bathys-helper: no peer credentials: {e}"),
                },
                Err(e) => eprintln!("bathys-helper: accept: {e}"),
            },
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helper::tests::{session, setup, wrong_passwords};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Instant;

    #[test]
    fn only_a_socket_systemd_passed_to_this_process_is_used() {
        assert!(activated(Some("4242"), Some("1"), 4242));
        assert!(!activated(Some("4243"), Some("1"), 4242), "passed to another process");
        assert!(!activated(Some("4242"), Some("2"), 4242), "more than one socket");
        assert!(!activated(None, Some("1"), 4242));
        assert!(!activated(Some("4242"), None, 4242));
    }

    #[test]
    fn the_passed_socket_is_closed_in_programs_the_helper_starts() {
        let d = tempfile::tempdir().unwrap();
        let fd = OwnedFd::from(UnixListener::bind(d.path().join("sock")).unwrap());
        fcntl_setfd(&fd, FdFlags::empty()).unwrap();
        let listener = listener(fd).unwrap();
        assert!(rustix::io::fcntl_getfd(&listener).unwrap().contains(FdFlags::CLOEXEC));
    }

    #[test]
    fn serve_answers_each_connection_with_its_peers_uid_then_exits_when_idle() {
        let d = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(d.path().join("sock")).unwrap();
        let mut t = setup();
        *t.h.sys.session.borrow_mut() = Some(session(rustix::process::geteuid().as_raw()));
        let clients: Vec<UnixStream> = (0..2).map(|_| UnixStream::connect(d.path().join("sock")).unwrap()).collect();
        for mut c in &clients {
            c.write_all(b"{\"op\":\"list\",\"p\":{}}\n").unwrap();
        }
        let start = Instant::now();
        serve(&listener, &mut t.h, Duration::from_millis(300)).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(300));
        let want = if rustix::process::geteuid().is_root() {
            "{\"e\":{\"code\":\"EBUSY\",\"message\":\"session not active\"},\"ok\":false}\n"
        } else {
            "{\"ok\":true,\"v\":[]}\n"
        };
        for c in &clients {
            // One line: a request refused unread makes the next read after it a reset.
            let mut reply = String::new();
            BufReader::new(c).read_line(&mut reply).unwrap();
            assert_eq!(reply, want, "uid 0 is never answered");
        }
        assert_eq!(t.h.sys.seat0_calls.get(), 2);
    }

    #[test]
    fn serve_does_not_exit_while_it_remembers_a_wrong_password() {
        let d = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(d.path().join("sock")).unwrap();
        let mut t = setup();
        wrong_passwords(&mut t, 1);
        let clock = t.h.sys.clock.clone();
        let later = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            *clock.lock().unwrap() += crate::helper::LOCKOUT;
        });
        let start = Instant::now();
        serve(&listener, &mut t.h, Duration::from_millis(100)).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(600));
        later.join().unwrap();
    }
}
