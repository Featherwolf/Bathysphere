// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.movies.*` (SPEC §5.3): Steam's boot and suspend animations in `config/uioverrides/movies`. Before a plugin
//! first writes one, the user's own file is saved to `data/plugin-data/<id>/movies-backup/`, with a note of what the
//! plugin wrote; `reset` puts it back, or removes the plugin's file when there was none.

use std::path::Path;

use bathys_proto::rpc::broker::SteamMovie;
use bathys_proto::ErrorCode;

use super::artwork::{ensure_dir, existing, open_dir_rw, sha_hex, write_into, Existing};
use crate::types::{internal, rpc_err, RpcResult};

/// The EBML header every webm starts with.
pub fn is_webm(b: &[u8]) -> bool {
    b.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
}

/// Write `video` as `movie` in Steam's `movies` dir, saving the user's own file first (blocking).
pub fn set(movies: &Path, backups: &Path, movie: SteamMovie, video: &[u8]) -> RpcResult<()> {
    ensure_dir(movies)?;
    ensure_dir(backups)?;
    let (m, b) = (open_dir_rw(movies)?, open_dir_rw(backups)?);
    let (name, note) = (movie.file(), format!("{}.written", movie.file()));
    // The first write saves what is there; a later one replaces only the plugin's own (a link or special file, or a
    // movie someone put there since, is left alone).
    match (existing(&b, &note)?, existing(&m, name)?) {
        (_, Existing::Other) => {
            return Err(rpc_err(ErrorCode::Eperm, "Steam's movie is a link or special file; it is left alone"))
        }
        (Existing::None, Existing::Regular(own)) => write_into(&b, name, &own)?,
        (Existing::Regular(w), Existing::Regular(now)) if sha_hex(&now).as_bytes() != w.as_slice() => {
            return Err(rpc_err(ErrorCode::Ebusy, "Steam's movie changed since the plugin set it; reset it first"))
        }
        _ => {}
    }
    write_into(&b, &note, sha_hex(video).as_bytes())?;
    write_into(&m, name, video)
}

/// Undo the plugin's `movie` (blocking): its file goes when it is still the one written, the user's comes back.
pub fn reset(movies: &Path, backups: &Path, movie: SteamMovie) -> RpcResult<()> {
    let Ok(b) = open_dir_rw(backups) else { return Ok(()) };
    let (name, note) = (movie.file(), format!("{}.written", movie.file()));
    let Existing::Regular(written) = existing(&b, &note)? else { return Ok(()) };
    let m = open_dir_rw(movies)?;
    if let Existing::Regular(now) = existing(&m, name)? {
        if sha_hex(&now).as_bytes() == written {
            rustix::fs::unlinkat(&m, name, rustix::fs::AtFlags::empty())
                .map_err(|e| internal(format!("movies: {e}")))?;
        }
    }
    // The saved movie goes back, and only then is it forgotten: while Steam holds another's, both stay.
    match (existing(&b, name)?, existing(&m, name)?) {
        (Existing::Regular(own), Existing::None) => write_into(&m, name, &own)?,
        (Existing::None, Existing::None) => {}
        _ => return Ok(()),
    }
    for f in [name, note.as_str()] {
        let _ = rustix::fs::unlinkat(&b, f, rustix::fs::AtFlags::empty());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_saves_the_users_movie_and_reset_brings_it_back() {
        let d = tempfile::tempdir().unwrap();
        let (movies, bk) = (d.path().join("movies"), d.path().join("bk"));
        let boot = movies.join("deck_startup.webm");
        std::fs::create_dir_all(&movies).unwrap();
        std::fs::write(&boot, b"\x1a\x45\xdf\xa3 user").unwrap();
        set(&movies, &bk, SteamMovie::Boot, b"\x1a\x45\xdf\xa3 ours 1").unwrap();
        set(&movies, &bk, SteamMovie::Boot, b"\x1a\x45\xdf\xa3 ours 2").unwrap();
        assert_eq!(std::fs::read(&boot).unwrap(), b"\x1a\x45\xdf\xa3 ours 2");
        reset(&movies, &bk, SteamMovie::Boot).unwrap();
        assert_eq!(std::fs::read(&boot).unwrap(), b"\x1a\x45\xdf\xa3 user", "the user's own, not the first write");
        // None of the user's: reset removes the plugin's; one changed since is left.
        set(&movies, &bk, SteamMovie::Suspend, b"\x1a\x45\xdf\xa3 ours").unwrap();
        reset(&movies, &bk, SteamMovie::Suspend).unwrap();
        assert!(!movies.join("steam_os_suspend.webm").exists());
        // Someone else's movie since: a set refuses it, a reset leaves it and keeps the user's, which comes back on
        // the plugin's reset once the other is gone.
        let throbber = movies.join("steam_os_suspend_from_throbber.webm");
        std::fs::write(&throbber, b"user").unwrap();
        set(&movies, &bk, SteamMovie::Throbber, b"\x1a\x45\xdf\xa3 ours").unwrap();
        std::fs::write(&throbber, b"someone else").unwrap();
        assert_eq!(set(&movies, &bk, SteamMovie::Throbber, b"\x1a\x45\xdf\xa3 2").unwrap_err().code, ErrorCode::Ebusy);
        reset(&movies, &bk, SteamMovie::Throbber).unwrap();
        assert_eq!(std::fs::read(&throbber).unwrap(), b"someone else");
        std::fs::remove_file(&throbber).unwrap();
        reset(&movies, &bk, SteamMovie::Throbber).unwrap();
        assert_eq!(std::fs::read(&throbber).unwrap(), b"user", "never lost");
        reset(&movies, &bk, SteamMovie::Boot).unwrap();
        // A link in Steam's folder is never written through.
        std::fs::remove_file(&boot).unwrap();
        std::os::unix::fs::symlink(d.path().join("elsewhere"), &boot).unwrap();
        assert_eq!(set(&movies, &bk, SteamMovie::Boot, b"\x1a\x45\xdf\xa3").unwrap_err().code, ErrorCode::Eperm);
        assert!(is_webm(b"\x1a\x45\xdf\xa3x") && !is_webm(b"RIFF"));
    }
}
