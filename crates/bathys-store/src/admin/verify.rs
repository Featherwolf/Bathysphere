// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-catalog verify`: check a repository directory the way a client would, and more.
//!
//! It runs the real client ([`crate::client::CatalogClient`]) against the directory through a
//! `file://` URL with a throw-away state directory, trusting either a given pinned root or the
//! repository's own `1.root.json`: the full TUF workflow with expiry enforced, the index targets,
//! every package target's custom metadata, and the catalog cross-check. Then, unlike a client,
//! it downloads every package and icon target and opens each package with the strict reader,
//! checks its manifest against the target metadata and that README.md and LICENSE are present.
//! Any problem fails the verification.

use std::path::Path;

use crate::client::{CatalogClient, ClientConfig, ClientLimits, Timeouts};
use anyhow::{anyhow, Context};

/// The result of a verification.
#[derive(Debug, Clone, Default)]
pub struct VerifyReport {
    /// Versions accepted (root, timestamp, snapshot, targets).
    pub versions: (u64, u64, u64, u64),
    /// Packages checked.
    pub packages: usize,
    /// Plugins in the catalog.
    pub plugins: usize,
    /// Problems found (empty when the repository verifies).
    pub problems: Vec<String>,
}

impl VerifyReport {
    /// No problems?
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Verify the repository at `dir`, trusting `pinned_root` (default: `metadata/1.root.json`).
pub async fn verify_repo(dir: &Path, pinned_root: Option<&Path>) -> anyhow::Result<VerifyReport> {
    let dir = dir
        .canonicalize()
        .with_context(|| format!("{}", dir.display()))?;
    let root = match pinned_root {
        Some(p) => p.to_path_buf(),
        None => dir.join("metadata/1.root.json"),
    };
    let scratch = tempfile::tempdir()?;
    let url = url::Url::from_directory_path(&dir)
        .map_err(|_| anyhow!("{} is not an absolute directory", dir.display()))?;
    let config = ClientConfig {
        catalog_url: crate::client::parse_catalog_url(url.as_str())?,
        root,
        tuf_dir: scratch.path().join("tuf"),
        install_seed: [0; 32],
        host_api: bathys_proto::HOST_API_VERSION,
        shipped_provider_refusals: Vec::new(),
        limits: ClientLimits::default(),
        timeouts: Timeouts::default(),
    };
    let client = CatalogClient::new(config)?;
    let mut report = VerifyReport::default();
    let refresh = client
        .refresh()
        .await
        .context("the repository does not verify as a TUF repository")?;
    report.versions = (
        refresh.root_version,
        refresh.timestamp_version,
        refresh.snapshot_version,
        refresh.targets_version,
    );
    report.problems.extend(refresh.warnings.iter().cloned());
    let view = client
        .view()
        .ok_or_else(|| anyhow!("no view after refresh"))?;
    report.plugins = view.catalog.plugins.len();
    for pt in view.packages.values() {
        match client.fetch_package(pt).await {
            Ok(pkg) => {
                if let Err(e) = pkg.check_catalog_files() {
                    report.problems.push(format!("{}: {e}", pt.name));
                }
                let listed = view
                    .catalog
                    .get(pt.custom.id.as_str())
                    .is_some_and(|e| e.versions.iter().any(|v| v.version == pt.custom.version));
                if !listed {
                    report
                        .problems
                        .push(format!("{}: signed but not listed in the catalog", pt.name));
                }
            }
            Err(e) => report.problems.push(format!("{}: {e}", pt.name)),
        }
        report.packages += 1;
    }
    // Versions without a package target are already in the refresh warnings.
    for e in &view.catalog.plugins {
        if let Some(icon) = &e.icon {
            match client.fetch(icon, 1024 * 1024).await {
                Ok(b) if b.starts_with(b"\x89PNG\r\n\x1a\n") => {}
                Ok(_) => report.problems.push(format!("{icon}: not a PNG")),
                Err(err) => report.problems.push(format!("{icon}: {err}")),
            }
        }
    }
    Ok(report)
}
