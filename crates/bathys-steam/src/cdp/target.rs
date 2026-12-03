// SPDX-License-Identifier: GPL-2.0-or-later
//! DevTools targets (`GET /json`) and picking Steam's `SharedJSContext`.
//!
//! [`TargetMatcher::shared_context`]: the first target in `/json` order whose URL contains one of
//! [`URL_MARKERS`] and whose title equals one of [`SHARED_CONTEXT_TITLES`]. The target type is not
//! checked. These are the titles and URLs Steam's gaming-mode UI has served its shared context
//! under; another CDP client that uses the same facts picks the same target.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{http, CdpEndpoint, CdpError};

/// Titles Steam has given its shared JS context.
pub const SHARED_CONTEXT_TITLES: [&str; 4] =
    ["SharedJSContext", "Steam Shared Context presented by Valve™", "Steam", "SP"];

/// URL substrings of Steam's gaming-mode UI pages.
pub const URL_MARKERS: [&str; 2] = ["https://steamloopback.host/routes/", "https://steamloopback.host/index.html"];

/// Largest `/json` response accepted.
const MAX_TARGETS_BODY: usize = 4 * 1024 * 1024;

/// One entry of `/json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInfo {
    /// Target id (changes when the renderer is recreated, e.g. Steam restart).
    pub id: String,
    /// Page title.
    #[serde(default)]
    pub title: String,
    /// Page URL.
    #[serde(default)]
    pub url: String,
    /// `page`, `iframe`, `service_worker`, ...
    #[serde(rename = "type", default)]
    pub target_type: String,
    /// `ws://…/devtools/page/<id>`.
    #[serde(default)]
    pub web_socket_debugger_url: Option<String>,
    /// Front-end URL.
    #[serde(default)]
    pub devtools_frontend_url: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: String,
}

/// Parse a `/json` body.
pub fn parse_targets(body: &[u8]) -> Result<Vec<TargetInfo>, CdpError> {
    serde_json::from_slice(body).map_err(|e| CdpError::InvalidResponse(format!("/json: {e}")))
}

/// Fetch the target list from `http://<endpoint>/json`.
pub async fn list_targets(endpoint: &CdpEndpoint, timeout: Duration) -> Result<Vec<TargetInfo>, CdpError> {
    let r = http::get(&endpoint.host, endpoint.port, "/json", timeout, MAX_TARGETS_BODY).await?;
    if r.status != 200 {
        return Err(CdpError::HttpStatus { url: endpoint.json_url(), status: r.status });
    }
    parse_targets(&r.body)
}

/// Rule for recognising the target to inject into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetMatcher {
    /// Accepted titles (exact match).
    pub titles: Vec<String>,
    /// The URL must contain one of these.
    pub url_markers: Vec<String>,
}

impl Default for TargetMatcher {
    fn default() -> Self {
        Self::shared_context()
    }
}

impl TargetMatcher {
    /// Steam's shared context (see the module docs).
    pub fn shared_context() -> Self {
        Self {
            titles: SHARED_CONTEXT_TITLES.iter().map(|s| (*s).to_owned()).collect(),
            url_markers: URL_MARKERS.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    /// The shared context's titles with other URL markers (tests serve a fake Steam page from a local server).
    pub fn with_url_markers<I, S>(markers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self { url_markers: markers.into_iter().map(Into::into).collect(), ..Self::shared_context() }
    }

    /// True if `t` is the shared context.
    pub fn matches(&self, t: &TargetInfo) -> bool {
        self.url_markers.iter().any(|m| t.url.contains(m.as_str())) && self.titles.contains(&t.title)
    }

    /// The first matching target, in list order.
    pub fn find<'a>(&self, targets: &'a [TargetInfo]) -> Option<&'a TargetInfo> {
        targets.iter().find(|t| self.matches(t))
    }
}

/// List targets and return the first that `matcher` accepts (`Ok(None)` if none does).
pub async fn find_target(
    endpoint: &CdpEndpoint,
    matcher: &TargetMatcher,
    timeout: Duration,
) -> Result<Option<TargetInfo>, CdpError> {
    let targets = list_targets(endpoint, timeout).await?;
    Ok(matcher.find(&targets).cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(title: &str, url: &str) -> TargetInfo {
        TargetInfo {
            id: title.into(),
            title: title.into(),
            url: url.into(),
            target_type: "page".into(),
            web_socket_debugger_url: None,
            devtools_frontend_url: None,
            description: String::new(),
        }
    }

    #[test]
    fn shared_context_rule() {
        let m = TargetMatcher::shared_context();
        assert!(m.matches(&t("SharedJSContext", "https://steamloopback.host/routes/library/home")));
        assert!(m.matches(&t("Steam", "https://steamloopback.host/index.html?x")));
        assert!(m.matches(&t("SP", "https://steamloopback.host/routes/")));
        assert!(!m.matches(&t("SharedJSContext", "https://steamloopback.host/other")));
        assert!(!m.matches(&t("Big Picture", "https://steamloopback.host/routes/")));
        assert!(!m.matches(&t("sharedjscontext", "https://steamloopback.host/routes/")));
        let list = vec![
            t("QuickAccess", "https://steamloopback.host/routes/qam"),
            t("SharedJSContext", "https://steamloopback.host/routes/"),
            t("Steam", "https://steamloopback.host/routes/"),
        ];
        assert_eq!(m.find(&list).unwrap().title, "SharedJSContext");
    }
}
