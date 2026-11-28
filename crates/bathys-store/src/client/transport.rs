// SPDX-License-Identifier: GPL-2.0-or-later
//! The transport tough fetches catalog files with.
//!
//! The catalog URL (`settings.catalogUrl`, §4) is `https://…`, an absolute `file:///…` without
//! `..`, or `http://` on 127.0.0.1, localhost or `[::1]`. Every request must stay under that base
//! URL (same scheme, host and port, path below it); redirects are followed only to `https://`
//! (at most 5), never to plain `http`. HTTP 404/410 is "file not found" (tough probes
//! `N.root.json` that way); other failures carry their cause so the client can tell "offline"
//! from "broken".
//!
//! Slow retrieval (a mirror that keeps a connection alive with a byte now and then, so a
//! refresh or download never ends and revocations never arrive): the response headers must
//! arrive within [`Timeouts::grace`], and after that grace period a body must keep an average of
//! at least [`Timeouts::min_rate`] bytes per second. The per-read timeout alone does not bound a
//! transfer: one byte every 29 seconds never trips a 30-second read timeout. TUF lengths and
//! tough's size limits bound endless data.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::{Stream, TryStreamExt};
use tough::{FilesystemTransport, Transport, TransportError, TransportErrorKind, TransportStream};
use url::Url;

use crate::error::StoreError;

/// An HTTP status other than 200 (the cause inside a [`TransportError`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("HTTP status {0}")]
pub struct HttpStatus(pub u16);

/// A response that arrived too slowly (the cause inside a [`TransportError`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("slow retrieval: {0}")]
pub struct TooSlow(pub String);

/// A request outside the catalog base URL (the cause inside a [`TransportError`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("refused to fetch {0}: outside the catalog URL")]
pub struct OutsideBase(pub String);

fn is_loopback_host(u: &Url) -> bool {
    matches!(
        u.host_str(),
        Some("127.0.0.1") | Some("localhost") | Some("[::1]")
    )
}

/// Check a `catalogUrl` against §4 and return it as a base URL (ending in `/`).
pub fn parse_catalog_url(s: &str) -> Result<Url, StoreError> {
    let bad = |why: &str| {
        StoreError::Config(format!(
            "catalogUrl `{}` is not allowed: {why}",
            s.escape_default()
        ))
    };
    if s.chars().any(|c| c.is_control() || c == '\\') {
        return Err(bad("control characters or backslashes"));
    }
    // `Url::parse` resolves dot segments, so look for them in the text first.
    let path_part = s.split_once("://").map(|(_, r)| r).unwrap_or(s);
    if path_part
        .split(['/', '?', '#'])
        .any(|seg| seg == ".." || seg.eq_ignore_ascii_case("%2e%2e") || seg == ".")
    {
        return Err(bad("`.` or `..` path segments"));
    }
    let mut u = Url::parse(s).map_err(|e| bad(&e.to_string()))?;
    if !u.username().is_empty() || u.password().is_some() {
        return Err(bad("credentials in the URL"));
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err(bad("query or fragment"));
    }
    match u.scheme() {
        "https" => {
            if u.host_str().is_none_or(str::is_empty) {
                return Err(bad("no host"));
            }
        }
        "http" => {
            if !is_loopback_host(&u) {
                return Err(bad(
                    "plain http is allowed only on 127.0.0.1, localhost or [::1]",
                ));
            }
        }
        "file" => {
            if u.host_str().is_some_and(|h| !h.is_empty()) || !s.starts_with("file:///") {
                return Err(bad("file URLs must be file:/// absolute paths"));
            }
        }
        _ => return Err(bad("only https, file and loopback http")),
    }
    if !u.path().ends_with('/') {
        let p = format!("{}/", u.path());
        u.set_path(&p);
    }
    Ok(u)
}

/// Is `url` inside `base` (same origin, path below it, no `..`)?
pub fn within(base: &Url, url: &Url) -> bool {
    url.scheme() == base.scheme()
        && url.host_str() == base.host_str()
        && url.port_or_known_default() == base.port_or_known_default()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path().starts_with(base.path())
        && !url.path().split('/').any(|s| s == ".." || s == ".")
}

/// Timeouts of the HTTP client.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// TCP + TLS connect.
    pub connect: Duration,
    /// Longest wait for the next bytes of a response.
    pub read: Duration,
    /// Longest wait for a response's headers, and the start-up time a body gets before
    /// [`Timeouts::min_rate`] applies.
    pub grace: Duration,
    /// Slowest average body rate accepted after [`Timeouts::grace`], in bytes per second: a
    /// body of `n` bytes must be complete within `grace + n / min_rate`.
    pub min_rate: u64,
    /// Longest whole [`crate::client::CatalogClient::refresh`] (TUF metadata and both index
    /// files).
    pub refresh: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            connect: Duration::from_secs(15),
            read: Duration::from_secs(30),
            grace: Duration::from_secs(30),
            min_rate: 4096,
            refresh: Duration::from_secs(600),
        }
    }
}

/// A body stream that fails once its average rate falls below the minimum (module docs).
struct RateGuard {
    inner: TransportStream,
    url: Url,
    start: tokio::time::Instant,
    grace: Duration,
    min_rate: u64,
    received: u64,
    deadline: Pin<Box<tokio::time::Sleep>>,
    done: bool,
}

impl RateGuard {
    fn new(inner: TransportStream, url: Url, t: &Timeouts) -> RateGuard {
        let start = tokio::time::Instant::now();
        RateGuard {
            inner,
            url,
            start,
            grace: t.grace,
            min_rate: t.min_rate.max(1),
            received: 0,
            deadline: Box::pin(tokio::time::sleep_until(start + t.grace)),
            done: false,
        }
    }

    fn due(&self) -> tokio::time::Instant {
        let secs = self.received / self.min_rate;
        let nanos = (self.received % self.min_rate) * 1_000_000_000 / self.min_rate;
        self.start + self.grace + Duration::new(secs, nanos as u32)
    }
}

impl Stream for RateGuard {
    type Item = <TransportStream as Stream>::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                self.received += chunk.len() as u64;
                let due = self.due();
                self.deadline.as_mut().reset(due);
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(other) => {
                self.done = true;
                Poll::Ready(other)
            }
            Poll::Pending => match self.deadline.as_mut().poll(cx) {
                Poll::Ready(()) => {
                    self.done = true;
                    let why = TooSlow(format!(
                        "{} bytes of {} in {:?}, below {} bytes/s after a {:?} grace period",
                        self.received,
                        self.url,
                        self.start.elapsed(),
                        self.min_rate,
                        self.grace
                    ));
                    Poll::Ready(Some(Err(TransportError::new_with_cause(
                        TransportErrorKind::Other,
                        &self.url,
                        why,
                    ))))
                }
                Poll::Pending => Poll::Pending,
            },
        }
    }
}

/// The catalog transport (see the module docs).
#[derive(Debug, Clone)]
pub struct CatalogTransport {
    base: Url,
    http: Option<reqwest::Client>,
    timeouts: Timeouts,
}

impl CatalogTransport {
    /// A transport for the catalog at `base` (already checked with [`parse_catalog_url`]).
    pub fn new(base: Url, timeouts: Timeouts) -> Result<CatalogTransport, StoreError> {
        let http = match base.scheme() {
            "file" => None,
            scheme => {
                let https_only = scheme == "https";
                let policy = reqwest::redirect::Policy::custom(move |attempt| {
                    if attempt.previous().len() >= 5 {
                        attempt.error("too many redirects")
                    } else if attempt.url().scheme() != "https" && https_only {
                        attempt.error("redirect away from https")
                    } else if !https_only
                        && attempt.url().scheme() != "https"
                        && !is_loopback_host(attempt.url())
                    {
                        attempt.error("redirect to plain http off loopback")
                    } else {
                        attempt.follow()
                    }
                });
                let mut b = reqwest::Client::builder()
                    .connect_timeout(timeouts.connect)
                    .read_timeout(timeouts.read)
                    .redirect(policy)
                    .user_agent(concat!("bathys-store/", env!("CARGO_PKG_VERSION")));
                if is_loopback_host(&base) {
                    // Never send loopback requests through a proxy.
                    b = b.no_proxy();
                }
                Some(
                    b.build()
                        .map_err(|e| StoreError::Config(format!("HTTP client: {e}")))?,
                )
            }
        };
        Ok(CatalogTransport {
            base,
            http,
            timeouts,
        })
    }

    /// The base URL.
    pub fn base(&self) -> &Url {
        &self.base
    }
}

#[async_trait::async_trait]
impl Transport for CatalogTransport {
    async fn fetch(&self, url: Url) -> Result<TransportStream, TransportError> {
        if !within(&self.base, &url) {
            return Err(TransportError::new_with_cause(
                TransportErrorKind::Other,
                &url,
                OutsideBase(url.to_string()),
            ));
        }
        let Some(client) = &self.http else {
            return FilesystemTransport.fetch(url).await;
        };
        let resp =
            match tokio::time::timeout(self.timeouts.grace, client.get(url.clone()).send()).await {
                Ok(r) => r.map_err(|e| {
                    TransportError::new_with_cause(TransportErrorKind::Other, &url, e)
                })?,
                Err(_) => {
                    return Err(TransportError::new_with_cause(
                        TransportErrorKind::Other,
                        &url,
                        TooSlow(format!(
                            "no response headers for {url} within {:?}",
                            self.timeouts.grace
                        )),
                    ))
                }
            };
        let status = resp.status().as_u16();
        match status {
            200 => {}
            404 | 410 => {
                return Err(TransportError::new_with_cause(
                    TransportErrorKind::FileNotFound,
                    &url,
                    HttpStatus(status),
                ))
            }
            s => {
                return Err(TransportError::new_with_cause(
                    TransportErrorKind::Other,
                    &url,
                    HttpStatus(s),
                ))
            }
        }
        let u = url.clone();
        let stream = resp
            .bytes_stream()
            .map_err(move |e| TransportError::new_with_cause(TransportErrorKind::Other, &u, e));
        Ok(Box::pin(RateGuard::new(
            Box::pin(stream),
            url,
            &self.timeouts,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_url_rules() {
        for ok in [
            "https://catalog.example.com/",
            "https://catalog.example.com/x",
            "http://127.0.0.1:8080/repo",
            "http://localhost/",
            "http://[::1]:9/",
            "file:///srv/catalog",
        ] {
            let u = parse_catalog_url(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
            assert!(u.path().ends_with('/'));
        }
        for bad in [
            "http://example.com/",
            "http://10.0.0.1/",
            "ftp://x/",
            "file://host/x",
            "file:///a/../b",
            "file:relative",
            "https://user:pw@example.com/",
            "https://example.com/?q=1",
            "https://example.com/#f",
            "https://example.com/a/../b",
            "javascript:alert(1)",
            "https://",
        ] {
            assert!(parse_catalog_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn within_base() {
        let b = parse_catalog_url("https://c.example.com/repo").unwrap();
        assert!(within(&b, &b.join("metadata/root.json").unwrap()));
        assert!(!within(
            &b,
            &Url::parse("https://c.example.com/other/x").unwrap()
        ));
        assert!(!within(
            &b,
            &Url::parse("https://evil.example.com/repo/x").unwrap()
        ));
        assert!(!within(
            &b,
            &Url::parse("http://c.example.com/repo/x").unwrap()
        ));
        assert!(!within(
            &b,
            &Url::parse("https://c.example.com:444/repo/x").unwrap()
        ));
    }
}
