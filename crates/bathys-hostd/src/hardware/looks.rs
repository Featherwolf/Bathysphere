// SPDX-License-Identifier: GPL-2.0-or-later
//! `display.look.*` (§5.3): hostd parses the plugin's `.cube` itself and hands gamescope only a
//! re-serialised copy in `$XDG_RUNTIME_DIR/bathysphere/looks/`.
//!
//! Accepted input ([`parse_cube`]): UTF-8 text; blank lines and `#` comments; at most one
//! `TITLE "…"`; exactly one `LUT_3D_SIZE n` with 2 ≤ n ≤ 65 before the data; `DOMAIN_MIN 0 0 0`
//! and `DOMAIN_MAX 1 1 1` (the defaults) only; then exactly n³ data lines of three finite decimal
//! numbers, each clamped to [0, 1]. Anything else (1D LUTs, other domains, a fourth column,
//! `inf`/`nan`, trailing keywords) is `EINVAL`. The output ([`Cube::serialise`]) holds only
//! `LUT_3D_SIZE` and the data with six decimals, so what gamescope reads is exactly what hostd
//! checked and no plugin text reaches it.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bathys_system::gamescope::looks::{GamescopeLooks, Look, LookControl};
use bathys_system::gamescope::session::GamescopeSession;

use crate::types::{rpc_err, ErrorCode, PluginId, RpcResult};

/// The largest `.cube` read from a package (a 65³ LUT is about 9 MiB of text).
pub const MAX_CUBE_BYTES: u64 = 16 * 1024 * 1024;
/// The largest edge (§5.3).
pub const MAX_EDGE: u32 = 65;

/// A parsed 3D LUT.
#[derive(Debug, Clone, PartialEq)]
pub struct Cube {
    /// Edge n.
    pub size: u32,
    /// n³ RGB entries in file order, each in [0, 1].
    pub data: Vec<[f64; 3]>,
}

fn bad(msg: impl Into<String>) -> String {
    msg.into()
}

fn parse_triplet(tokens: &[&str]) -> Option<[f64; 3]> {
    if tokens.len() != 3 {
        return None;
    }
    let mut out = [0.0; 3];
    for (o, t) in out.iter_mut().zip(tokens) {
        // Plain decimals only: digits, one dot, an optional sign and exponent.
        if !t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E')) {
            return None;
        }
        let v: f64 = t.parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        *o = v.clamp(0.0, 1.0);
    }
    Some(out)
}

/// Parse a `.cube` (module docs). Errors are messages for `EINVAL`.
pub fn parse_cube(bytes: &[u8]) -> Result<Cube, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| bad("the LUT is not UTF-8 text"))?;
    let mut size: Option<u32> = None;
    let mut title = false;
    let mut data: Vec<[f64; 3]> = Vec::new();
    for (n, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw).trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_ascii_whitespace().collect();
        let first = tokens[0];
        if first.starts_with(|c: char| c.is_ascii_alphabetic()) {
            if !data.is_empty() {
                return Err(bad(format!("line {}: a keyword after the data", n + 1)));
            }
            match first {
                "TITLE" if !title && size.is_none() => title = true,
                "LUT_3D_SIZE" if size.is_none() => {
                    let s = (tokens.len() == 2)
                        .then(|| tokens[1].parse::<u32>().ok())
                        .flatten()
                        .filter(|s| (2..=MAX_EDGE).contains(s))
                        .ok_or_else(|| bad(format!("line {}: LUT_3D_SIZE must be 2 to {MAX_EDGE}", n + 1)))?;
                    size = Some(s);
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let want = if first == "DOMAIN_MIN" { 0.0 } else { 1.0 };
                    let ok = parse_triplet(&tokens[1..]).is_some_and(|v| v.iter().all(|x| *x == want))
                        && tokens[1..].iter().all(|t| t.parse::<f64>().is_ok_and(|x| x == want));
                    if !ok {
                        return Err(bad(format!("line {}: only the default {first} is accepted", n + 1)));
                    }
                }
                _ => return Err(bad(format!("line {}: `{first}` is not accepted", n + 1))),
            }
            continue;
        }
        let Some(s) = size else {
            return Err(bad(format!("line {}: data before LUT_3D_SIZE", n + 1)));
        };
        let v = parse_triplet(&tokens)
            .ok_or_else(|| bad(format!("line {}: a data line is three finite decimal numbers", n + 1)))?;
        if data.len() as u64 >= u64::from(s).pow(3) {
            return Err(bad("more data lines than LUT_3D_SIZE³"));
        }
        data.push(v);
    }
    let size = size.ok_or_else(|| bad("no LUT_3D_SIZE line"))?;
    let want = u64::from(size).pow(3);
    if data.len() as u64 != want {
        return Err(bad(format!("LUT_3D_SIZE {size} needs {want} data lines, found {}", data.len())));
    }
    Ok(Cube { size, data })
}

impl Cube {
    /// The canonical text gamescope receives.
    pub fn serialise(&self) -> String {
        let mut out = String::with_capacity(self.data.len() * 27 + 16);
        out.push_str(&format!("LUT_3D_SIZE {}\n", self.size));
        for [r, g, b] in &self.data {
            out.push_str(&format!("{r:.6} {g:.6} {b:.6}\n"));
        }
        out
    }
}

/// Read a package file without following a symlink at its last component, regular files only,
/// at most [`MAX_CUBE_BYTES`].
pub fn read_package_file(path: &Path) -> std::io::Result<Vec<u8>> {
    use rustix::fs::{Mode, OFlags};
    let fd =
        rustix::fs::open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?;
    let f = File::from(fd);
    if !f.metadata()?.file_type().is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut buf = Vec::new();
    f.take(MAX_CUBE_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_CUBE_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the LUT is larger than 16 MiB"));
    }
    Ok(buf)
}

/// Parse the plugin's look and write the re-serialised copy into `looks_dir` (0700, owned by
/// `uid`) as `<plugin>--<look>.cube` (0600). Returns the copy's path.
pub fn prepare(
    package_dir: &Path,
    lut: &str,
    looks_dir: &Path,
    uid: u32,
    plugin: &PluginId,
    id: &str,
) -> RpcResult<PathBuf> {
    // The manifest validator already restricted `lut` to a package path under `assets/`.
    if lut.split('/').any(|s| s.is_empty() || s == "." || s == "..") || lut.starts_with('/') {
        return Err(rpc_err(ErrorCode::Einval, "the look's LUT path is not a package path"));
    }
    let bytes = read_package_file(&package_dir.join(lut))
        .map_err(|e| rpc_err(ErrorCode::Einval, format!("the look's LUT cannot be read: {e}")))?;
    let cube = parse_cube(&bytes).map_err(|e| rpc_err(ErrorCode::Einval, format!("invalid LUT: {e}")))?;
    crate::util::fs::ensure_private_dir(looks_dir, uid)
        .map_err(|e| rpc_err(ErrorCode::Einternal, format!("cannot prepare the looks directory: {e}")))?;
    let path = looks_dir.join(format!("{plugin}--{id}.cube"));
    crate::util::fs::write_atomic(&path, cube.serialise().as_bytes(), 0o600)
        .map_err(|e| rpc_err(ErrorCode::Einternal, format!("cannot write the look: {e}")))?;
    Ok(path)
}

/// Where hostd looks for the gamescope session (§2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionPaths {
    /// `XDG_RUNTIME_DIR` (relative Wayland socket names resolve against it).
    pub runtime_dir: Option<PathBuf>,
    /// The session's environment file: bathys-proto's `Paths::gamescope_environment_file`, the
    /// file hostd's gamescope environment is read from.
    pub environment_file: Option<PathBuf>,
}

/// Where looks go.
#[derive(Clone)]
pub enum LookBackend {
    /// A fixed implementation (the in-memory fake).
    Fixed(Arc<dyn LookControl>),
    /// The gamescope session found from hostd's gamescope environment (§2) each time.
    Gamescope(SessionPaths),
}

impl std::fmt::Debug for LookBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LookBackend::Fixed(_) => f.write_str("LookBackend::Fixed"),
            LookBackend::Gamescope(p) => f.debug_tuple("LookBackend::Gamescope").field(p).finish(),
        }
    }
}

impl LookBackend {
    /// The look control for now; `ENOTSUP` outside a gamescope session.
    pub fn control(&self, gamescope_env: &[(&'static str, String)]) -> RpcResult<Arc<dyn LookControl>> {
        match self {
            LookBackend::Fixed(c) => Ok(c.clone()),
            LookBackend::Gamescope(paths) => {
                let mut env: HashMap<String, String> =
                    gamescope_env.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
                if let Some(d) = paths.runtime_dir.as_ref().and_then(|d| d.to_str()) {
                    env.insert("XDG_RUNTIME_DIR".into(), d.to_owned());
                }
                let session = GamescopeSession::detect_with(&env, paths.environment_file.as_deref())
                    .ok_or_else(|| rpc_err(ErrorCode::Enotsup, "looks need a gamescope session (Game Mode)"))?;
                Ok(Arc::new(GamescopeLooks::new(session)))
            }
        }
    }
}

/// A look as gamescope gets it.
pub fn look_for(path: &Path) -> Look {
    Look { g22: path.to_path_buf(), pq: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bathys_system::gamescope::looks::{identity_cube, validate_cube};

    #[test]
    fn identity_round_trips_and_gamescope_accepts_the_copy() {
        let src = identity_cube(4);
        let c = parse_cube(src.as_bytes()).unwrap();
        assert_eq!(c.size, 4);
        assert_eq!(c.data.len(), 64);
        let out = c.serialise();
        assert_eq!(validate_cube(&out).unwrap(), 4);
        assert_eq!(parse_cube(out.as_bytes()).unwrap(), c);
    }

    #[test]
    fn clamps_and_keywords() {
        let mut t = String::from("# warm\nTITLE \"Warm\"\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1.0 1 1\nLUT_3D_SIZE 2\n");
        for i in 0..8 {
            t.push_str(if i == 0 { "-0.5 1.5 0.25\r\n" } else { "0 0 0\n" });
        }
        let c = parse_cube(t.as_bytes()).unwrap();
        assert_eq!(c.data[0], [0.0, 1.0, 0.25]);
        assert!(!c.serialise().contains("TITLE"), "nothing of the plugin's text survives");
    }

    #[test]
    fn refuses_everything_else() {
        let body = |n: usize| "0 0 0\n".repeat(n);
        let cases = [
            format!("LUT_3D_SIZE 1\n{}", body(1)),
            format!("LUT_3D_SIZE 66\n{}", body(1)),
            format!("LUT_3D_SIZE 2\n{}", body(7)),
            format!("LUT_3D_SIZE 2\n{}", body(9)),
            format!("LUT_1D_SIZE 2\nLUT_3D_SIZE 2\n{}", body(8)),
            format!("DOMAIN_MAX 2 2 2\nLUT_3D_SIZE 2\n{}", body(8)),
            format!("LUT_3D_SIZE 2\n{}TITLE \"late\"\n", body(8)),
            format!("LUT_3D_SIZE 2\nnan 0 0\n{}", body(7)),
            format!("LUT_3D_SIZE 2\ninf 0 0\n{}", body(7)),
            format!("LUT_3D_SIZE 2\n0x1p0 0 0\n{}", body(7)),
            format!("LUT_3D_SIZE 2\n0 0 0 0\n{}", body(7)),
            format!("{}LUT_3D_SIZE 2\n", body(8)),
            "LUT_3D_SIZE 2 2\n".to_owned(),
            String::new(),
        ];
        for c in &cases {
            assert!(parse_cube(c.as_bytes()).is_err(), "{c:?}");
        }
        assert!(parse_cube(&[0xff, 0xfe]).is_err());
    }

    #[test]
    fn prepare_writes_a_private_copy_and_refuses_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let pkg = d.path().join("pkg");
        std::fs::create_dir_all(pkg.join("assets")).unwrap();
        std::fs::write(pkg.join("assets/warm.cube"), identity_cube(2)).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", pkg.join("assets/link.cube")).unwrap();
        let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(d.path()).unwrap());
        let looks = d.path().join("run/looks");
        let id = PluginId::new("io.example.looks.t").unwrap();
        let p = prepare(&pkg, "assets/warm.cube", &looks, uid, &id, "warm").unwrap();
        assert!(p.starts_with(&looks));
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&p).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(prepare(&pkg, "assets/link.cube", &looks, uid, &id, "l").unwrap_err().code, ErrorCode::Einval);
        assert_eq!(prepare(&pkg, "assets/../x.cube", &looks, uid, &id, "l").unwrap_err().code, ErrorCode::Einval);
    }
}
