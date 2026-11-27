// SPDX-License-Identifier: GPL-2.0-or-later
//! 3D-LUT "looks" (SPEC §3.3 `display.looks`, §5.3 `display.look.set/clear`).
//!
//! gamescope applies a look as a 3D LUT in `.cube` format, separately for SDR content
//! (gamma 2.2, "g22") and HDR content (PQ). It offers two ways in (see
//! [`super::version`] for the version ranges):
//!
//! 1. [`LookMethod::ControlProtocol`]: `gamescope_control.set_look(fd g22, fd pq, flags)` and
//!    `unset_look` (control v5+, feature `look`). gamescope reads both fds; an fd that does
//!    not contain a valid LUT leaves that slot empty, so a look with only a g22 LUT sends
//!    `/dev/null` for PQ (HDR content then stays unmodified). Preferred.
//! 2. [`LookMethod::RootAtom`]: root-window STRING properties `GAMESCOPE_COLOR_LOOK_G22` /
//!    `GAMESCOPE_COLOR_LOOK_PQ` holding an absolute path that gamescope opens itself.
//!    Used when the control global is missing or too old.
//!
//! gamescope silently drops a LUT it cannot parse (`LoadCubeLut` in `color_helpers.cpp`
//! returns `nullptr`), so [`validate_cube_bytes`] re-implements that parser and every look
//! is checked here first. `LoadCubeLut` reads the file with `fgets(line, 2048)` and
//! `sscanf`: the first line matching `"LUT_3D_SIZE %d"` sets the edge n (2 ≤ n ≤ 128, else
//! the LUT is rejected at once); after it, every line for which `"%f %f %f"` converts three
//! values is one entry, everything else (`DOMAIN_MIN`, comments, `TITLE`) is ignored; the
//! LUT is valid only with exactly n³ entries. The emulation follows the C semantics that
//! matter: lines longer than 2047 bytes are split into several `fgets` lines, a NUL byte
//! ends a line for `sscanf`, the bytes need not be UTF-8, and `%d`/`%f` take the longest
//! numeric prefix (`0.1-0.2-0.3` is three values). A line whose meaning depends on libc
//! corner cases (hex floats, `inf`/`nan`, an exponent without digits) is refused rather than
//! guessed, so a LUT accepted here is always one gamescope accepts.
//!
//! The file is opened once ([`open_cube`]: non-blocking, regular files only, at most
//! [`MAX_CUBE_BYTES`]), validated from that descriptor, and the same descriptor is what
//! `set_look` sends, so the file cannot change between the check and gamescope's read.
//! (The root-atom fallback passes a path, which gamescope opens itself.)
//!
//! A look is global to the gamescope session and survives our disconnect. Steam (or
//! another tool) can replace or unset it at any time; nothing tells us when.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::os::fd::AsFd;

use super::protocol::control::gamescope_control::LookFlags;
use super::session::GamescopeSession;
use super::wayland::{
    blocking, open_socket, ControlSession, WaylandProbe, CONTROL_SET_LOOK_SINCE, DEFAULT_TIMEOUT,
};
use super::x11::{with_x11, GamescopeX11};
use crate::error::{Error, Result};
use crate::fs_util::{open_regular, read_capped};

/// Largest LUT file accepted (a 128³ LUT in text is about 60 MB).
pub const MAX_CUBE_BYTES: u64 = 64 * 1024 * 1024;

/// A look: the SDR LUT and, optionally, a separate HDR (PQ) LUT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Look {
    /// `.cube` file for gamma 2.2 (SDR) content.
    pub g22: PathBuf,
    /// `.cube` file for PQ (HDR) content; `None` leaves HDR content unmodified.
    pub pq: Option<PathBuf>,
}

impl Look {
    /// The look for a manifest `looks[].lut` entry (SPEC §3.2): `lut` resolved inside the
    /// extracted package `package_dir`, applied to SDR content only (see
    /// [`Look::pq`]). Refuses with [`Error::InvalidArgument`] an absolute path, a `..` or
    /// empty component, a path whose canonical form leaves the package (a symlink pointing
    /// out, which `bathys-store` never extracts but a tampered install could contain), and
    /// anything that is not a regular file. The returned path is canonical.
    pub fn from_package(package_dir: &Path, lut: &str) -> Result<Look> {
        use std::path::Component;
        let rel = Path::new(lut);
        if lut.is_empty()
            || rel
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(Error::invalid(format!(
                "look path {lut:?} must be relative and stay inside the package"
            )));
        }
        let root = std::fs::canonicalize(package_dir)
            .map_err(|e| Error::invalid(format!("{}: {e}", package_dir.display())))?;
        let full = std::fs::canonicalize(root.join(rel))
            .map_err(|e| Error::invalid(format!("{lut}: {e}")))?;
        if !full.starts_with(&root) {
            return Err(Error::invalid(format!(
                "look path {lut:?} resolves outside the package"
            )));
        }
        if !std::fs::metadata(&full).is_ok_and(|m| m.is_file()) {
            return Err(Error::invalid(format!("{lut}: not a regular file")));
        }
        Ok(Look {
            g22: full,
            pq: None,
        })
    }
}

/// How a look was (or would be) applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LookMethod {
    /// `gamescope_control.set_look`.
    ControlProtocol,
    /// `GAMESCOPE_COLOR_LOOK_G22`/`_PQ` root atoms.
    RootAtom,
    /// The in-memory [`FakeLooks`].
    Fake,
}

/// Result of [`LookControl::probe`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookSupport {
    /// `set_look` is usable on the Wayland socket.
    pub control: bool,
    /// The X root belongs to gamescope, so the look atoms are read.
    pub root_atom: bool,
    /// The method [`LookControl::apply`] will use.
    pub preferred: Option<LookMethod>,
}

/// `fgets(line, sizeof(line) = 2048, f)`: at most 2047 bytes, ending after a `\n` if one
/// comes first.
const FGETS_MAX: usize = 2047;

fn fgets_lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = data;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let lim = rest.len().min(FGETS_MAX);
        let end = rest[..lim]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(lim, |i| i + 1);
        let (line, tail) = rest.split_at(end);
        rest = tail;
        // sscanf sees a C string: it ends at the first NUL.
        Some(line.split(|&b| b == 0).next().unwrap_or(&[]))
    })
}

/// C `isspace` in the "C" locale (gamescope never calls `setlocale`).
fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn skip_space(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && is_c_space(s[i]) {
        i += 1;
    }
    i
}

fn digits(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    i
}

/// One `%f` conversion at `i`. `Some(Ok(end))` on success, `Some(Err(()))` on a definite
/// matching failure, `None` when the outcome depends on libc corner cases.
fn scan_float(s: &[u8], i: usize) -> Option<std::result::Result<usize, ()>> {
    let mut j = skip_space(s, i);
    if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
        j += 1;
    }
    let Some(&c) = s.get(j) else {
        return Some(Err(()));
    };
    if matches!(c, b'i' | b'I' | b'n' | b'N') {
        return None; // inf / infinity / nan(...)
    }
    if c == b'0' && matches!(s.get(j + 1), Some(b'x' | b'X')) {
        return None; // hex float
    }
    let int_end = digits(s, j);
    let mut end = int_end;
    let mut have_digits = int_end > j;
    if s.get(end) == Some(&b'.') {
        let frac_end = digits(s, end + 1);
        have_digits |= frac_end > end + 1;
        end = frac_end;
    }
    if !have_digits {
        // "-", ".", "-." or a letter: strtod consumes nothing, scanf fails the conversion.
        return Some(Err(()));
    }
    if matches!(s.get(end), Some(b'e' | b'E')) {
        let mut k = end + 1;
        if matches!(s.get(k), Some(b'+' | b'-')) {
            k += 1;
        }
        let exp_end = digits(s, k);
        if exp_end == k {
            return None; // "1e", "1e+": scanf consumed more than strtod accepts
        }
        end = exp_end;
    }
    Some(Ok(end))
}

/// `sscanf(line, "%f %f %f") == 3`, or `None` if that cannot be decided safely.
fn is_lut_entry(line: &[u8]) -> Option<bool> {
    let mut i = 0;
    for _ in 0..3 {
        match scan_float(line, i)? {
            Ok(end) => i = skip_space(line, end), // the " " directive
            Err(()) => return Some(false),
        }
    }
    Some(true)
}

/// `sscanf(line, "LUT_3D_SIZE %d", &n) == 1`, returning `n` as glibc stores it in an `int`
/// (`strtol` saturating at `LONG_MIN`/`LONG_MAX`, then truncated to 32 bits).
fn lut_size_line(line: &[u8]) -> Option<i32> {
    let rest = line.strip_prefix(b"LUT_3D_SIZE")?;
    let mut i = skip_space(rest, 0);
    let negative = match rest.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let end = digits(rest, i);
    if end == i {
        return None;
    }
    let mut v: i128 = 0;
    for &d in &rest[i..end] {
        v = (v * 10 + i128::from(d - b'0')).min(i128::from(i64::MAX) + 1);
    }
    let v = if negative { -v } else { v };
    let long = v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    Some(long as i32)
}

/// Check a `.cube` LUT the way gamescope's `LoadCubeLut` does (see the module docs);
/// returns the edge size. Errors are [`Error::InvalidArgument`].
pub fn validate_cube_bytes(data: &[u8]) -> Result<u32> {
    let mut edge: Option<u32> = None;
    let mut values = 0u64;
    for (n, line) in fgets_lines(data).enumerate() {
        match edge {
            None => {
                if let Some(size) = lut_size_line(line) {
                    if !(2..=128).contains(&size) {
                        return Err(Error::invalid(format!(
                            "LUT_3D_SIZE {size} outside 2..=128"
                        )));
                    }
                    edge = Some(size as u32);
                }
            }
            Some(_) => match is_lut_entry(line) {
                Some(true) => values += 1,
                Some(false) => {}
                None => {
                    return Err(Error::invalid(format!(
                        "line {}: {:?} uses inf/nan, a hex float or an exponent without digits; \
                         gamescope's reading of it depends on libc details",
                        n + 1,
                        String::from_utf8_lossy(line).trim_end()
                    )))
                }
            },
        }
    }
    let n = edge.ok_or_else(|| Error::invalid("no LUT_3D_SIZE line"))?;
    let expected = u64::from(n).pow(3);
    if values != expected {
        return Err(Error::invalid(format!(
            "LUT_3D_SIZE {n} needs {expected} entries, found {values}"
        )));
    }
    Ok(n)
}

/// [`validate_cube_bytes`] for text.
pub fn validate_cube(text: &str) -> Result<u32> {
    validate_cube_bytes(text.as_bytes())
}

/// Open a `.cube` file once and validate it from that descriptor: non-blocking open,
/// regular files only (a FIFO or device is refused without blocking), at most
/// [`MAX_CUBE_BYTES`]. Returns the file rewound to the start, ready to be sent to
/// gamescope, and the LUT edge size.
pub fn open_cube(path: &Path) -> Result<(File, u32)> {
    let bad = |e: &dyn std::fmt::Display| Error::invalid(format!("{}: {e}", path.display()));
    let mut file = open_regular(path).map_err(|e| bad(&e))?;
    let data = read_capped(&mut file, MAX_CUBE_BYTES).map_err(|e| bad(&e))?;
    let edge = validate_cube_bytes(&data).map_err(|e| bad(&e))?;
    file.seek(SeekFrom::Start(0))?;
    Ok((file, edge))
}

/// Read and validate a `.cube` file (see [`open_cube`]).
pub fn validate_cube_file(path: &Path) -> Result<u32> {
    open_cube(path).map(|(_, edge)| edge)
}

/// Applying and clearing looks. Implemented by [`GamescopeLooks`] and [`FakeLooks`].
#[async_trait]
pub trait LookControl: Send + Sync {
    /// Which mechanism is available now.
    async fn probe(&self) -> Result<LookSupport>;
    /// Validate and apply `look`; returns the method used.
    async fn apply(&self, look: &Look) -> Result<LookMethod>;
    /// Remove any look.
    async fn clear(&self) -> Result<()>;
}

/// Looks on a real gamescope session.
#[derive(Debug, Clone)]
pub struct GamescopeLooks {
    session: GamescopeSession,
    timeout: Duration,
}

impl GamescopeLooks {
    /// Use `session` (from [`GamescopeSession::detect`]).
    pub fn new(session: GamescopeSession) -> Self {
        GamescopeLooks {
            session,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// Change the per-exchange timeout (default 3 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn wayland_probe(&self) -> Option<WaylandProbe> {
        let socket = self.session.wayland_socket()?;
        super::wayland::probe_wayland(&socket, self.timeout)
            .await
            .ok()
    }

    async fn x11<T: Send + 'static>(
        &self,
        f: impl FnOnce(&GamescopeX11) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let display = self
            .session
            .x_display
            .clone()
            .ok_or_else(|| Error::unsupported("gamescope X display unknown"))?;
        let name = display.clone();
        with_x11(Some(display), self.timeout, move |x| {
            if !x.is_gamescope()? {
                return Err(Error::unsupported(format!(
                    "X display {name} is not gamescope's"
                )));
            }
            f(x)
        })
        .await
    }

    async fn control<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut ControlSession) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let socket = self
            .session
            .wayland_socket()
            .ok_or_else(|| Error::unsupported("no gamescope Wayland socket"))?;
        let (stream, guard) = open_socket(&socket)?;
        blocking(guard, self.timeout, "gamescope_control", move || {
            let mut s = ControlSession::open(stream)?;
            f(&mut s)
        })
        .await
    }
}

fn check_control(s: &ControlSession) -> Result<()> {
    let ok = s.probe().supports_control_looks()
        && s.control
            .as_ref()
            .is_some_and(|c| wayland_client::Proxy::version(c) >= CONTROL_SET_LOOK_SINCE);
    if ok {
        Ok(())
    } else {
        Err(Error::unsupported("gamescope_control has no set_look"))
    }
}

#[async_trait]
impl LookControl for GamescopeLooks {
    async fn probe(&self) -> Result<LookSupport> {
        let control = self
            .wayland_probe()
            .await
            .is_some_and(|p| p.supports_control_looks());
        let root_atom = self.x11(|_| Ok(())).await.is_ok();
        let preferred = if control {
            Some(LookMethod::ControlProtocol)
        } else if root_atom {
            Some(LookMethod::RootAtom)
        } else {
            None
        };
        Ok(LookSupport {
            control,
            root_atom,
            preferred,
        })
    }

    async fn apply(&self, look: &Look) -> Result<LookMethod> {
        let g22 = std::fs::canonicalize(&look.g22)
            .map_err(|e| Error::invalid(format!("{}: {e}", look.g22.display())))?;
        let pq = match &look.pq {
            Some(p) => Some(
                std::fs::canonicalize(p)
                    .map_err(|e| Error::invalid(format!("{}: {e}", p.display())))?,
            ),
            None => None,
        };
        // Open and validate once; these very descriptors go to gamescope.
        let (g22_file, pq_file) = {
            let (g, p) = (g22.clone(), pq.clone());
            tokio::task::spawn_blocking(move || {
                let (g22_file, _) = open_cube(&g)?;
                let pq_file = match p {
                    Some(p) => open_cube(&p)?.0,
                    // An fd without a valid LUT empties the PQ slot (HDR stays unmodified).
                    None => File::open("/dev/null")?,
                };
                Ok::<_, Error>((g22_file, pq_file))
            })
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e)))??
        };

        let via_control = self
            .control(move |s| {
                check_control(s)?;
                s.control.as_ref().expect("checked").set_look(
                    g22_file.as_fd(),
                    pq_file.as_fd(),
                    LookFlags::empty(),
                );
                s.roundtrip()
            })
            .await;
        match via_control {
            Ok(()) => return Ok(LookMethod::ControlProtocol),
            Err(e) if !e.is_unsupported() => return Err(e),
            Err(_) => {}
        }
        self.x11(move |x| x.set_look_atoms(Some(&g22), pq.as_deref()))
            .await?;
        Ok(LookMethod::RootAtom)
    }

    async fn clear(&self) -> Result<()> {
        let via_control = self
            .control(|s| {
                check_control(s)?;
                s.control.as_ref().expect("checked").unset_look();
                s.roundtrip()
            })
            .await;
        // Also drop root atoms a previous RootAtom apply left behind.
        let via_atoms = self
            .x11(|x| {
                let st = x.root_state()?;
                if st.look_g22.is_some() || st.look_pq.is_some() {
                    x.set_look_atoms(None, None)?;
                }
                Ok(())
            })
            .await;
        match (via_control, via_atoms) {
            (Ok(()), _) | (_, Ok(())) => Ok(()),
            (Err(e), Err(_)) if !e.is_unsupported() => Err(e),
            (Err(_), Err(e)) => Err(e),
        }
    }
}

/// In-memory [`LookControl`]. Validates LUTs exactly like the real one.
#[derive(Debug, Clone, Default)]
pub struct FakeLooks {
    current: Arc<Mutex<Option<Look>>>,
    unsupported: bool,
}

impl FakeLooks {
    /// A fake that accepts looks.
    pub fn new() -> Self {
        Self::default()
    }

    /// A fake without look support (every call is `ENOTSUP`).
    pub fn unsupported() -> Self {
        FakeLooks {
            unsupported: true,
            ..Self::default()
        }
    }

    /// The look currently applied.
    pub fn current(&self) -> Option<Look> {
        self.current
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[async_trait]
impl LookControl for FakeLooks {
    async fn probe(&self) -> Result<LookSupport> {
        Ok(if self.unsupported {
            LookSupport::default()
        } else {
            LookSupport {
                control: false,
                root_atom: false,
                preferred: Some(LookMethod::Fake),
            }
        })
    }

    async fn apply(&self, look: &Look) -> Result<LookMethod> {
        if self.unsupported {
            return Err(Error::unsupported("looks not available"));
        }
        validate_cube_file(&look.g22)?;
        if let Some(p) = &look.pq {
            validate_cube_file(p)?;
        }
        *self.current.lock().unwrap_or_else(|p| p.into_inner()) = Some(look.clone());
        Ok(LookMethod::Fake)
    }

    async fn clear(&self) -> Result<()> {
        if self.unsupported {
            return Err(Error::unsupported("looks not available"));
        }
        *self.current.lock().unwrap_or_else(|p| p.into_inner()) = None;
        Ok(())
    }
}

/// An identity LUT of edge `n` in `.cube` format (tests, and a "neutral" look).
pub fn identity_cube(n: u32) -> String {
    let mut s = format!(
        "TITLE \"identity\"\nLUT_3D_SIZE {n}\nDOMAIN_MIN 0.0 0.0 0.0\nDOMAIN_MAX 1.0 1.0 1.0\n"
    );
    let d = (n - 1).max(1) as f32;
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                s.push_str(&format!(
                    "{:.6} {:.6} {:.6}\n",
                    r as f32 / d,
                    g as f32 / d,
                    b as f32 / d
                ));
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_validation() {
        assert_eq!(validate_cube(&identity_cube(2)).unwrap(), 2);
        assert_eq!(validate_cube(&identity_cube(17)).unwrap(), 17);
        assert_eq!(
            validate_cube("# c\nLUT_3D_SIZE 1\n0 0 0\n")
                .unwrap_err()
                .code(),
            "EINVAL"
        );
        assert_eq!(
            validate_cube("LUT_3D_SIZE 129\n").unwrap_err().code(),
            "EINVAL"
        );
        assert_eq!(validate_cube("0 0 0\n").unwrap_err().code(), "EINVAL");
        let short: String = identity_cube(2)
            .lines()
            .take(10)
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(validate_cube(&short).unwrap_err().code(), "EINVAL");
        let long = identity_cube(2) + "0.5 0.5 0.5\n";
        assert_eq!(validate_cube(&long).unwrap_err().code(), "EINVAL");
        // Values before LUT_3D_SIZE are ignored, as gamescope does.
        let pre = format!("0.1 0.1 0.1\n{}", identity_cube(2));
        assert_eq!(validate_cube(&pre).unwrap(), 2);
    }

    /// Eight entries for a 2³ LUT, without header.
    fn entries2() -> String {
        identity_cube(2)
            .lines()
            .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
            .map(|l| format!("{l}\n"))
            .collect()
    }

    /// `entries2` without its first line (seven entries).
    fn entries2_minus_one() -> String {
        entries2()
            .lines()
            .skip(1)
            .map(|l| format!("{l}\n"))
            .collect()
    }

    #[test]
    fn cube_validation_follows_fgets_and_sscanf() {
        // fgets(2048) splits a long line: the tail of a 2047+ byte comment line that reads as
        // three floats is an entry for gamescope. One extra entry -> gamescope rejects, so
        // must we (a line-based parser would have accepted this file).
        let long_comment = format!("#{}0.5 0.5 0.5\n", "x".repeat(FGETS_MAX - 1));
        let extra = format!("LUT_3D_SIZE 2\n{}{long_comment}", entries2());
        assert_eq!(validate_cube(&extra).unwrap_err().code(), "EINVAL");
        // ... and with one real entry fewer, the split tail makes it exactly 8.
        let ok = format!("LUT_3D_SIZE 2\n{}{long_comment}", entries2_minus_one());
        assert_eq!(validate_cube(&ok).unwrap(), 2);
        // A 2047-byte line including its newline is one fgets line: not an entry.
        let fits = format!("#{}0 0 0\n", "x".repeat(FGETS_MAX - 7));
        assert_eq!(fits.len(), FGETS_MAX);
        assert_eq!(
            validate_cube(&format!("LUT_3D_SIZE 2\n{}{fits}", entries2())).unwrap(),
            2
        );

        // Not UTF-8 (a Latin-1 TITLE) is fine: gamescope reads bytes.
        let mut latin1 = b"TITLE \"Caf\xe9\"\n".to_vec();
        latin1.extend_from_slice(format!("LUT_3D_SIZE 2\n{}", entries2()).as_bytes());
        assert_eq!(validate_cube_bytes(&latin1).unwrap(), 2);

        // A NUL ends the line for sscanf: "0 0\0 0" has two values only.
        let mut nul = format!("LUT_3D_SIZE 2\n{}", entries2()).into_bytes();
        nul.extend_from_slice(b"0 0\x00 0\n");
        assert_eq!(validate_cube_bytes(&nul).unwrap(), 2);

        // %f takes the longest numeric prefix: "0.1-0.2-0.3" is three values (an entry),
        // "0.5x 0 0" only one (not an entry), "1.5.3 0" three (1.5, .3, 0: an entry).
        let packed = format!("LUT_3D_SIZE 2\n{}0.1-0.2-0.3\n", entries2_minus_one());
        assert_eq!(validate_cube(&packed).unwrap(), 2);
        let junk = format!("LUT_3D_SIZE 2\n{}0.5x 0 0\n", entries2());
        assert_eq!(validate_cube(&junk).unwrap(), 2);
        let dots = format!("LUT_3D_SIZE 2\n{}1.5.3 0\n", entries2_minus_one());
        assert_eq!(validate_cube(&dots).unwrap(), 2);

        // libc corner cases are refused, not guessed.
        for odd in ["1e 0 0", "0x1p-1 0 0", "inf 0 0", "0 nan 0", "1e+ 0 0"] {
            let t = format!("LUT_3D_SIZE 2\n{}{odd}\n", entries2());
            let e = validate_cube(&t).unwrap_err();
            assert!(e.to_string().contains("libc"), "{odd}: {e}");
        }

        // "LUT_3D_SIZE %d": a line without a number does not count and the search goes on;
        // no space is needed; trailing junk after the digits is ignored.
        let t = format!("LUT_3D_SIZE abc\nLUT_3D_SIZE2junk\n{}", entries2());
        assert_eq!(validate_cube(&t).unwrap(), 2);
        // Leading whitespace does not match the literal.
        assert!(validate_cube(&format!(" LUT_3D_SIZE 2\n{}", entries2())).is_err());
        // glibc stores strtol's result in an int: 2^32 + 2 is 2, huge values saturate.
        assert_eq!(lut_size_line(b"LUT_3D_SIZE 4294967298\n"), Some(2));
        assert_eq!(
            lut_size_line(b"LUT_3D_SIZE 99999999999999999999999\n"),
            Some(-1)
        );
        assert_eq!(
            lut_size_line(b"LUT_3D_SIZE -99999999999999999999999"),
            Some(0)
        );
        assert_eq!(lut_size_line(b"LUT_3D_SIZE +17"), Some(17));
        assert_eq!(lut_size_line(b"LUT_3D_SIZE -"), None);
        let t = format!("LUT_3D_SIZE 4294967298\n{}", entries2());
        assert_eq!(validate_cube(&t).unwrap(), 2);
    }

    #[test]
    fn look_from_package_stays_inside() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.cube");
        std::fs::write(&secret, identity_cube(2)).unwrap();
        let pkg = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pkg.path().join("assets")).unwrap();
        std::fs::write(pkg.path().join("assets/warm.cube"), identity_cube(2)).unwrap();
        symlink(&secret, pkg.path().join("assets/escape.cube")).unwrap();
        symlink(outside.path(), pkg.path().join("assets/dir")).unwrap();
        // A symlink inside the package that stays inside is fine.
        symlink("warm.cube", pkg.path().join("assets/alias.cube")).unwrap();

        let ok = Look::from_package(pkg.path(), "assets/warm.cube").unwrap();
        assert!(ok.g22.is_absolute());
        assert!(ok.g22.ends_with("assets/warm.cube"));
        assert_eq!(ok.pq, None);
        assert!(Look::from_package(pkg.path(), "./assets/alias.cube").is_ok());
        for bad in [
            "",
            "/etc/passwd",
            "../secret.cube",
            "assets/../../secret.cube",
            "assets/escape.cube",
            "assets/dir/secret.cube",
            "assets",
            "assets/missing.cube",
        ] {
            assert_eq!(
                Look::from_package(pkg.path(), bad).unwrap_err().code(),
                "EINVAL",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn open_cube_refuses_special_files_and_rewinds() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("ok.cube");
        std::fs::write(&good, identity_cube(3)).unwrap();
        let (mut f, edge) = open_cube(&good).unwrap();
        assert_eq!(edge, 3);
        let mut back = String::new();
        f.read_to_string(&mut back).unwrap();
        assert_eq!(
            back,
            identity_cube(3),
            "descriptor is rewound for gamescope"
        );

        let zero = dir.path().join("zero.cube");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        assert_eq!(validate_cube_file(&zero).unwrap_err().code(), "EINVAL");
        let fifo = dir.path().join("fifo.cube");
        if std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success())
        {
            let start = std::time::Instant::now();
            assert_eq!(validate_cube_file(&fifo).unwrap_err().code(), "EINVAL");
            assert!(start.elapsed() < std::time::Duration::from_secs(2));
        } else {
            eprintln!("SKIP: mkfifo not available");
        }
        assert_eq!(
            validate_cube_file(&dir.path().join("missing.cube"))
                .unwrap_err()
                .code(),
            "EINVAL"
        );
    }

    #[tokio::test]
    async fn fake_looks() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("warm.cube");
        std::fs::write(&good, identity_cube(4)).unwrap();
        let bad = dir.path().join("bad.cube");
        std::fs::write(&bad, "LUT_3D_SIZE 4\n0 0 0\n").unwrap();
        let f = FakeLooks::new();
        assert_eq!(
            f.apply(&Look {
                g22: good.clone(),
                pq: None
            })
            .await
            .unwrap(),
            LookMethod::Fake
        );
        assert_eq!(f.current().unwrap().g22, good);
        assert_eq!(
            f.apply(&Look { g22: bad, pq: None })
                .await
                .unwrap_err()
                .code(),
            "EINVAL"
        );
        f.clear().await.unwrap();
        assert!(f.current().is_none());
        assert!(FakeLooks::unsupported()
            .apply(&Look {
                g22: good,
                pq: None
            })
            .await
            .unwrap_err()
            .is_unsupported());
    }
}
