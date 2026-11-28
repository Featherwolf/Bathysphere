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

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, Ipv6Addr};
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
    fn decky_is_an_other_client() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("55")).unwrap();
        std::fs::write(d.path().join("55/comm"), "PluginLoader\n").unwrap();
        assert_eq!(other_clients(d.path()), ["decky"]);
    }
}
