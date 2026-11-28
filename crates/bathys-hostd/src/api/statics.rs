// SPDX-License-Identifier: GPL-2.0-or-later
//! The web UI's files (`GET /` and `/app/*`, §8.1) and the response headers of every static
//! path. Owner: M4.
//!
//! Files come from `$prefix/share/bathysphere/web/` only: `/` is `index.html`, `/app/<path>` is
//! `app/<path>`. A path segment is `[A-Za-z0-9_-][A-Za-z0-9._-]*` (no hidden files, no `..`, no
//! percent-encoding), no symlink is followed, only regular files of an allowlisted type are
//! served, at most [`MAX_WEB_FILE_BYTES`].

use std::path::{Path, PathBuf};

use bytes::Bytes;
use http::{header, HeaderValue, Response, StatusCode};
use http_body_util::Full;

use bathys_proto::api::{ASSET_CSP, REFERRER_POLICY, X_FRAME_OPTIONS};

/// Largest web UI file served.
pub const MAX_WEB_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// A response body.
pub type Body = Full<Bytes>;

/// The content type of a web UI file by extension (others are not served).
pub fn web_content_type(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    Some(match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "json" | "map" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "woff2" => "font/woff2",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

fn segment_ok(s: &str) -> bool {
    let mut b = s.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && s.len() <= 128
}

/// The file behind a web UI request path (`/` or `/app/...`), or `None` (404).
pub fn web_file(web_dir: &Path, url_path: &str) -> Option<PathBuf> {
    let rel: Vec<&str> = if url_path == "/" {
        vec!["index.html"]
    } else {
        let rest = url_path.strip_prefix("/app/")?;
        let segs: Vec<&str> = rest.split('/').collect();
        if segs.is_empty() || segs.len() > 16 || !segs.iter().all(|s| segment_ok(s)) {
            return None;
        }
        std::iter::once("app").chain(segs).collect()
    };
    web_content_type(rel.last()?)?;
    let mut p = web_dir.to_owned();
    for seg in rel {
        p.push(seg);
        if std::fs::symlink_metadata(&p).ok()?.file_type().is_symlink() {
            return None;
        }
    }
    std::fs::symlink_metadata(&p).ok()?.is_file().then_some(p)
}

/// A plain-text response (errors).
pub fn plain(status: StatusCode, body: &'static str) -> Response<Body> {
    let mut r = Response::new(Full::new(Bytes::from_static(body.as_bytes())));
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// A web UI page or file with the §8.1 headers (`csp` is `web_ui_csp` of hostd's media groups).
pub fn web_response(bytes: Vec<u8>, content_type: &'static str, csp: &HeaderValue) -> Response<Body> {
    let mut r = Response::new(Full::new(Bytes::from(bytes)));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_SECURITY_POLICY, csp.clone());
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static(REFERRER_POLICY));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static(X_FRAME_OPTIONS));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// A re-encoded image (`/plugin-assets/`, `/media/`) with the §8.1 asset headers.
pub fn image_response(bytes: &[u8], mime: &'static str) -> Response<Body> {
    let ct = match mime {
        "image/png" => "image/png",
        "image/webp" => "image/webp",
        // Only the media worker's two output formats are ever served.
        _ => return plain(StatusCode::NOT_FOUND, "not found\n"),
    };
    let mut r = Response::new(Full::new(Bytes::copy_from_slice(bytes)));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(ASSET_CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_paths_are_confined() {
        let d = tempfile::tempdir().unwrap();
        let web = d.path().join("web");
        std::fs::create_dir_all(web.join("app/sub")).unwrap();
        std::fs::write(web.join("index.html"), b"<!doctype html>").unwrap();
        std::fs::write(web.join("app/main.js"), b"x").unwrap();
        std::fs::write(web.join("app/sub/a.css"), b"x").unwrap();
        std::fs::write(web.join("app/.hidden.js"), b"x").unwrap();
        std::fs::write(web.join("app/run.sh"), b"x").unwrap();
        std::fs::write(d.path().join("secret.js"), b"x").unwrap();
        std::os::unix::fs::symlink(d.path().join("secret.js"), web.join("app/link.js")).unwrap();
        assert_eq!(web_file(&web, "/"), Some(web.join("index.html")));
        assert_eq!(web_file(&web, "/app/main.js"), Some(web.join("app/main.js")));
        assert_eq!(web_file(&web, "/app/sub/a.css"), Some(web.join("app/sub/a.css")));
        for bad in [
            "/app/.hidden.js",
            "/app/run.sh",
            "/app/../secret.js",
            "/app/%2e%2e/secret.js",
            "/app/link.js",
            "/app/",
            "/app//main.js",
            "/index.html",
            "/app/sub",
        ] {
            assert_eq!(web_file(&web, bad), None, "{bad}");
        }
    }

    #[test]
    fn image_headers() {
        let r = image_response(b"x", "image/png");
        assert_eq!(r.headers()[header::CONTENT_SECURITY_POLICY], ASSET_CSP);
        assert_eq!(r.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(image_response(b"x", "text/html").status(), StatusCode::NOT_FOUND);
    }
}
