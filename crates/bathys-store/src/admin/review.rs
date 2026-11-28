// SPDX-License-Identifier: GPL-2.0-or-later
//! The tools/review check report (`check.json`, schema `bathys-review/check@1`) that
//! `bathys-catalog add-package --review` requires (§9.3).
//!
//! The report must be about this package: its `contentSha256` (sha256 over sorted path and file
//! hashes, the same for a directory and its `.bpk`) must equal the package's, and its manifest id
//! and version must match. A report with high or critical findings is refused unless the
//! maintainer passes `--allow-findings` (their explicit decision after reading it).

use anyhow::{bail, Context};
use serde::Deserialize;

use crate::package::Package;

/// The report schema this tool reads.
pub const CHECK_SCHEMA: &str = "bathys-review/check@1";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    kind: String,
    #[serde(default)]
    sha256: Option<String>,
    content_sha256: String,
}

#[derive(Debug, Deserialize)]
struct ManifestSummary {
    id: Option<String>,
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Finding {
    rule: String,
    severity: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    schema: String,
    input: Input,
    manifest: ManifestSummary,
    #[serde(default)]
    findings: Vec<Finding>,
    max_severity: String,
}

/// A parsed check report.
#[derive(Debug)]
pub struct ReviewReport {
    raw: Raw,
}

/// What [`ReviewReport::check`] found worth printing.
#[derive(Debug, Default)]
pub struct ReviewCheck {
    /// Notes (not errors).
    pub notes: Vec<String>,
}

impl ReviewReport {
    /// Parse `check.json`.
    pub fn parse(bytes: &[u8]) -> anyhow::Result<ReviewReport> {
        let raw: Raw = serde_json::from_slice(bytes)
            .context("review report is not a tools/review check.json")?;
        if raw.schema != CHECK_SCHEMA {
            bail!(
                "review report schema is `{}`, expected `{CHECK_SCHEMA}`",
                raw.schema
            );
        }
        Ok(ReviewReport { raw })
    }

    /// The report's highest severity.
    pub fn max_severity(&self) -> &str {
        &self.raw.max_severity
    }

    /// Check that the report is about `pkg` and has no blocking findings.
    pub fn check(&self, pkg: &Package, allow_findings: bool) -> anyhow::Result<ReviewCheck> {
        let mut out = ReviewCheck::default();
        let digest = pkg.content_digest();
        if self.raw.input.content_sha256 != digest {
            bail!(
                "the review report is about other content (contentSha256 {} != this package's {digest}); review this exact package",
                self.raw.input.content_sha256
            );
        }
        if self.raw.input.kind == "bpk" {
            if let Some(s) = &self.raw.input.sha256 {
                if s != pkg.sha256() {
                    out.notes.push(format!("the review read another build of the same files (sha256 {s}); contents are identical"));
                }
            }
        }
        let m = pkg.manifest();
        if self.raw.manifest.id.as_deref() != Some(m.id.as_str())
            || self.raw.manifest.version.as_deref() != Some(m.version.to_string().as_str())
        {
            bail!(
                "the review report's manifest ({:?} {:?}) is not {} {}",
                self.raw.manifest.id,
                self.raw.manifest.version,
                m.id,
                m.version
            );
        }
        let blocking: Vec<&Finding> = self
            .raw
            .findings
            .iter()
            .filter(|f| matches!(f.severity.as_str(), "critical" | "high"))
            .collect();
        if matches!(self.raw.max_severity.as_str(), "critical" | "high") || !blocking.is_empty() {
            let rules: Vec<&str> = blocking.iter().map(|f| f.rule.as_str()).collect();
            if !allow_findings {
                bail!("the review report has {} finding(s) ({}); pass --allow-findings only after reading and accepting them", self.raw.max_severity, rules.join(", "));
            }
            out.notes.push(format!(
                "accepted {} finding(s): {}",
                self.raw.max_severity,
                rules.join(", ")
            ));
        }
        Ok(out)
    }
}
