// SPDX-License-Identifier: GPL-2.0-or-later
//! Who owns Steam's DevTools listener (§4 "Shim").
//!
//! Before connecting, hostd checks that every socket listening on the DevTools port belongs to
//! hostd's uid (the `uid` column of `/proc/net/tcp` and `tcp6`) and that every process holding
//! one of them (found through `/proc/<pid>/fd` links `socket:[<inode>]`) is a `steamwebhelper`
//! of hostd's uid. Otherwise it does not connect and health reports `cdp.bind: "foreign"`. A
//! listener on a non-loopback address is reported as `bind: "any"` (the debug-port notice warns
//! about it). Known other CDP users (Decky's `PluginLoader`) are listed in `otherClients`.
//!
//! Scanning every process's descriptors is done only when the listening inodes change; a known
//! owner is re-checked by looking at its own descriptor table.
//!
//! The check and the connection are not one step: Steam could exit and another program bind the
//! port in between. So after connecting, and before sending anything, hostd finds the far end of
//! its own connection in `/proc/net/tcp*` (the established socket whose local address is the
//! connection's peer address and whose remote address is hostd's end) and checks that one of the
//! checked owners holds that socket ([`peer_held_by`]); otherwise it closes the connection.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use bathys_proto::api::CdpBind;

/// One listening socket on the port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listening {
    /// Bound to a loopback address.
    pub loopback: bool,
    /// The socket's owner uid.
    pub uid: u32,
    /// Socket inode.
    pub inode: u64,
}

fn parse_v4(hex: &str) -> Option<Ipv4Addr> {
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(Ipv4Addr::from(n.to_le_bytes()))
}

fn parse_v6(hex: &str) -> Option<Ipv6Addr> {
    if hex.len() != 32 {
        return None;
    }
    let mut b = [0u8; 16];
    for i in 0..4 {
        let w = u32::from_str_radix(&hex[i * 8..i * 8 + 8], 16).ok()?;
        b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    Some(Ipv6Addr::from(b))
}

/// The sockets in LISTEN state on `port` in one `/proc/net/tcp*` text.
pub fn parse_net_tcp(text: &str, port: u16) -> Vec<Listening> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 || f[3] != "0A" {
            continue;
        }
        let Some((addr, p)) = f[1].split_once(':') else { continue };
        if u16::from_str_radix(p, 16).ok() != Some(port) {
            continue;
        }
        let loopback = match addr.len() {
            8 => parse_v4(addr).is_some_and(|a| a.is_loopback()),
            32 => {
                parse_v6(addr).is_some_and(|a| a.is_loopback() || a.to_ipv4_mapped().is_some_and(|m| m.is_loopback()))
            }
            _ => false,
        };
        let (Ok(uid), Ok(inode)) = (f[7].parse::<u32>(), f[9].parse::<u64>()) else { continue };
        out.push(Listening { loopback, uid, inode });
    }
    out
}

fn canonical(a: SocketAddr) -> SocketAddr {
    match a.ip() {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(a, |v4| SocketAddr::new(IpAddr::V4(v4), a.port())),
        IpAddr::V4(_) => a,
    }
}

fn parse_sockaddr(field: &str) -> Option<SocketAddr> {
    let (addr, p) = field.split_once(':')?;
    let port = u16::from_str_radix(p, 16).ok()?;
    let ip = match addr.len() {
        8 => IpAddr::V4(parse_v4(addr)?),
        32 => IpAddr::V6(parse_v6(addr)?),
        _ => return None,
    };
    Some(canonical(SocketAddr::new(ip, port)))
}

/// The inodes of the established sockets in one `/proc/net/tcp*` text whose local address is
/// `local` and whose remote address is `remote` (IPv4-mapped IPv6 addresses compare as IPv4).
pub fn established(text: &str, local: SocketAddr, remote: SocketAddr) -> Vec<u64> {
    let (local, remote) = (canonical(local), canonical(remote));
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 || f[3] != "01" {
            continue;
        }
        if parse_sockaddr(f[1]) != Some(local) || parse_sockaddr(f[2]) != Some(remote) {
            continue;
        }
        if let Ok(inode) = f[9].parse::<u64>() {
            if inode != 0 {
                out.push(inode);
            }
        }
    }
    out
}

/// Is the far end of hostd's connection held by one of `owners`? `ours` and `theirs` are the
/// connection's local and peer addresses as hostd's socket sees them. The far end is the
/// established socket with local address `theirs` and remote address `ours`; it must be found,
/// and every such socket must be in the descriptor table of a pid in `owners`. Fails closed: no
/// owners, no socket found, or an unreadable table is `false`.
pub fn peer_held_by(proc_root: &Path, ours: SocketAddr, theirs: SocketAddr, owners: &BTreeSet<u32>) -> bool {
    if owners.is_empty() {
        return false;
    }
    let mut inodes = BTreeSet::new();
    for f in ["net/tcp", "net/tcp6"] {
        if let Ok(t) = std::fs::read_to_string(proc_root.join(f)) {
            inodes.extend(established(&t, theirs, ours));
        }
    }
    !inodes.is_empty() && inodes.iter().all(|&i| !holders(proc_root, &BTreeSet::from([i]), Some(owners)).is_empty())
}

/// What the check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenerReport {
    /// `cdp.bind`.
    pub bind: CdpBind,
    /// The listening inodes (a new set means a new Steam start).
    pub inodes: BTreeSet<u64>,
    /// The pids holding them (when found).
    pub owners: BTreeSet<u32>,
}

impl ListenerReport {
    /// May hostd connect?
    pub fn usable(&self) -> bool {
        matches!(self.bind, CdpBind::Loopback | CdpBind::Any)
    }
}

/// The processes (pids) whose descriptor tables hold one of `inodes`, among `candidates` (all
/// numeric entries of `proc_root` when `None`). Only tables hostd may read are seen: other uids'
/// processes never show up, which makes their sockets "foreign".
pub fn holders(proc_root: &Path, inodes: &BTreeSet<u64>, candidates: Option<&BTreeSet<u32>>) -> BTreeSet<u32> {
    let want: BTreeSet<String> = inodes.iter().map(|i| format!("socket:[{i}]")).collect();
    let pids: Vec<u32> = match candidates {
        Some(c) => c.iter().copied().collect(),
        None => std::fs::read_dir(proc_root)
            .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
            .unwrap_or_default(),
    };
    let mut out = BTreeSet::new();
    for pid in pids {
        let Ok(fds) = std::fs::read_dir(proc_root.join(pid.to_string()).join("fd")) else { continue };
        for fd in fds.flatten() {
            if let Ok(t) = std::fs::read_link(fd.path()) {
                if t.to_str().is_some_and(|s| want.contains(s)) {
                    out.insert(pid);
                    break;
                }
            }
        }
    }
    out
}

/// `comm` of `pid`.
pub fn comm(proc_root: &Path, pid: u32) -> Option<String> {
    std::fs::read_to_string(proc_root.join(pid.to_string()).join("comm"))
        .ok()
        .map(|s| s.trim_end_matches('\n').to_owned())
}

fn pid_uid(proc_root: &Path, pid: u32) -> Option<u32> {
    std::fs::metadata(proc_root.join(pid.to_string())).ok().map(|m| m.uid())
}

/// Check the listener on `port`. `known_owners` are the pids found last time for the same
/// inodes (re-checked cheaply); a full scan runs when they no longer hold the sockets.
pub fn check(
    proc_root: &Path,
    port: u16,
    uid: u32,
    names: &[String],
    known_owners: Option<&BTreeSet<u32>>,
) -> ListenerReport {
    let mut sockets = Vec::new();
    for f in ["net/tcp", "net/tcp6"] {
        if let Ok(t) = std::fs::read_to_string(proc_root.join(f)) {
            sockets.extend(parse_net_tcp(&t, port));
        }
    }
    let inodes: BTreeSet<u64> = sockets.iter().map(|s| s.inode).collect();
    if sockets.is_empty() {
        return ListenerReport { bind: CdpBind::Closed, inodes, owners: BTreeSet::new() };
    }
    let foreign = |owners| ListenerReport { bind: CdpBind::Foreign, inodes: inodes.clone(), owners };
    if sockets.iter().any(|s| s.uid != uid) {
        return foreign(BTreeSet::new());
    }
    let mut owners = known_owners.map(|k| holders(proc_root, &inodes, Some(k))).unwrap_or_default();
    if owners.is_empty() || known_owners.is_some_and(|k| &owners != k) {
        owners = holders(proc_root, &inodes, None);
    }
    let ok = !owners.is_empty()
        && owners
            .iter()
            .all(|&p| pid_uid(proc_root, p) == Some(uid) && comm(proc_root, p).is_some_and(|c| names.contains(&c)));
    if !ok {
        return foreign(owners);
    }
    let bind = if sockets.iter().all(|s| s.loopback) { CdpBind::Loopback } else { CdpBind::Any };
    ListenerReport { bind, inodes, owners }
}

/// Known other CDP users found by process name (§8.2 `otherClients`): Decky Loader runs as
/// `PluginLoader` (often as root; `comm` is readable for every process).
pub const KNOWN_CDP_CLIENTS: &[(&str, &str)] = &[("decky", "PluginLoader")];

/// The ids of the known CDP users running now.
pub fn other_clients(proc_root: &Path) -> Vec<String> {
    let mut found = BTreeSet::new();
    if let Ok(rd) = std::fs::read_dir(proc_root) {
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            if let Some(c) = comm(proc_root, pid) {
                for (id, name) in KNOWN_CDP_CLIENTS {
                    if c == *name {
                        found.insert((*id).to_owned());
                    }
                }
            }
        }
    }
    found.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1F91 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0000000000000000 100 0 0 10 0
   2: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4444 1 0000000000000000 100 0 0 10 0
   3: 0100007F:1F90 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 4545 1 0000000000000000 100 0 0 10 0
";

    #[test]
    fn parses_listening_sockets() {
        let l = parse_net_tcp(TCP, 8080);
        assert_eq!(
            l,
            vec![
                Listening { loopback: true, uid: 1000, inode: 4242 },
                Listening { loopback: false, uid: 0, inode: 4444 }
            ]
        );
        let v6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 77 1
   1: 0000000000000000FFFF00000100007F:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 78 1
   2: 00000000000000000000000000000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 79 1
";
        let l = parse_net_tcp(v6, 8080);
        assert_eq!(l.iter().map(|s| s.loopback).collect::<Vec<_>>(), [true, true, false]);
    }

    fn fake_proc(d: &Path, comm_name: &str, tcp: &str) {
        std::fs::create_dir_all(d.join("net")).unwrap();
        std::fs::write(d.join("net/tcp"), tcp).unwrap();
        std::fs::create_dir_all(d.join("100/fd")).unwrap();
        std::fs::write(d.join("100/comm"), format!("{comm_name}\n")).unwrap();
        std::os::unix::fs::symlink("socket:[4242]", d.join("100/fd/7")).unwrap();
        std::os::unix::fs::symlink("/dev/null", d.join("100/fd/0")).unwrap();
    }

    fn uid_of(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().uid()
    }

    #[test]
    fn ownership_rules() {
        let d = tempfile::tempdir().unwrap();
        let me = uid_of(d.path());
        let tcp = TCP.replace(" 1000 ", &format!(" {me} ")).lines().take(2).collect::<Vec<_>>().join("\n");
        fake_proc(d.path(), "steamwebhelper", &tcp);
        let names = vec!["steamwebhelper".to_owned()];
        let r = check(d.path(), 8080, me, &names, None);
        assert_eq!(r.bind, CdpBind::Loopback);
        assert_eq!(r.owners.iter().copied().collect::<Vec<_>>(), [100]);
        assert!(r.usable());
        // Cheap re-check with the known owner.
        assert_eq!(check(d.path(), 8080, me, &names, Some(&r.owners)).bind, CdpBind::Loopback);
        // Another uid's socket: foreign.
        assert_eq!(check(d.path(), 8080, me.wrapping_add(1), &names, None).bind, CdpBind::Foreign);
        // Not Steam's helper: foreign.
        std::fs::write(d.path().join("100/comm"), "python3\n").unwrap();
        assert_eq!(check(d.path(), 8080, me, &names, None).bind, CdpBind::Foreign);
        // Nobody listening: closed.
        assert_eq!(check(d.path(), 9999, me, &names, None).bind, CdpBind::Closed);
    }

    #[test]
    fn the_far_end_of_a_connection_must_be_held_by_a_checked_owner() {
        let d = tempfile::tempdir().unwrap();
        fake_proc(d.path(), "steamwebhelper", TCP);
        std::os::unix::fs::symlink("socket:[4545]", d.path().join("100/fd/9")).unwrap();
        let ours: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let theirs: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let owners = BTreeSet::from([100]);
        // The accepted socket (127.0.0.1:8080 -> 127.0.0.1:40000, inode 4545) is pid 100's.
        assert_eq!(established(TCP, theirs, ours), [4545]);
        assert!(peer_held_by(d.path(), ours, theirs, &owners));
        // Another process holds it (Steam exited and something else took the port).
        assert!(!peer_held_by(d.path(), ours, theirs, &BTreeSet::from([101])));
        assert!(!peer_held_by(d.path(), ours, theirs, &BTreeSet::new()));
        // No such connection in the table (a listening socket is not one, nor our own end).
        assert!(!peer_held_by(d.path(), "127.0.0.1:40001".parse().unwrap(), theirs, &owners));
        assert!(!peer_held_by(d.path(), theirs, ours, &owners));
        // The same pid, but the socket is no longer in its table.
        std::fs::remove_file(d.path().join("100/fd/9")).unwrap();
        assert!(!peer_held_by(d.path(), ours, theirs, &owners));
        // An IPv6 table with an IPv4-mapped entry, seen from an IPv4 connection.
        let v6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0000000000000000FFFF00000100007F:1F90 0000000000000000FFFF00000100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 4646 1
";
        std::fs::write(d.path().join("net/tcp6"), v6).unwrap();
        std::fs::write(d.path().join("net/tcp"), "  sl  local_address rem_address   st\n").unwrap();
        std::os::unix::fs::symlink("socket:[4646]", d.path().join("100/fd/10")).unwrap();
        assert!(peer_held_by(d.path(), ours, theirs, &owners));
        let mapped: SocketAddr = "[::ffff:127.0.0.1]:8080".parse().unwrap();
        assert!(peer_held_by(d.path(), ours, mapped, &owners));
    }

    #[test]
    fn decky_is_an_other_client() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("55")).unwrap();
        std::fs::write(d.path().join("55/comm"), "PluginLoader\n").unwrap();
        assert_eq!(other_clients(d.path()), ["decky"]);
    }
}
