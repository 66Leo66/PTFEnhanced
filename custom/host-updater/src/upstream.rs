//! Official upstream Punktfunk Windows installer planning, verification, and download.
//!
//! Uses `pf-update-check`'s pinned Ed25519 keys to resolve official signed upstream installers so
//! fresh installs and upstream version bumps (e.g. 0.48 -> 0.49 drivers and tray) run in one flow.

use crate::apply::Logger;
use crate::payload::UpstreamInstallerMeta;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamPlan {
    Run {
        reason: String,
        target_version: String,
        required: bool,
    },
    Skip {
        reason: String,
    },
}

/// Extract the base upstream `major.minor.patch` from a PTFEnhanced version string.
pub fn target_upstream_version(ptf_version: &str) -> Option<String> {
    let trimmed = ptf_version
        .trim()
        .strip_prefix('v')
        .or_else(|| ptf_version.trim().strip_prefix('V'))
        .unwrap_or(ptf_version.trim());
    let core = trimmed.split('-').next()?;
    let (maj, min, pat) = parse_semver(core)?;
    Some(format!("{maj}.{min}.{pat}"))
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
    let core = s.split('-').next()?;
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_valid_sha256(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Decide whether to install or upgrade official upstream Punktfunk before applying the overlay.
pub fn plan_upstream(
    has_existing_install: bool,
    installed_upstream_version: Option<&str>,
    target_version: Option<&str>,
    force_upstream: bool,
    skip_upstream: bool,
) -> Result<UpstreamPlan> {
    if skip_upstream {
        if !has_existing_install {
            bail!(
                "no existing Punktfunk install found; omit --skip-upstream or install official Punktfunk first"
            );
        }
        return Ok(UpstreamPlan::Skip {
            reason: "upstream step skipped by --skip-upstream".into(),
        });
    }

    let Some(target) = target_version else {
        if !has_existing_install {
            bail!("can't determine upstream baseline version for fresh install");
        }
        return Ok(UpstreamPlan::Skip {
            reason: "payload version has no semver baseline; applying overlay only".into(),
        });
    };

    if !has_existing_install {
        return Ok(UpstreamPlan::Run {
            reason: format!("fresh install (installing official Punktfunk {target} first)"),
            target_version: target.to_string(),
            required: true,
        });
    }

    if force_upstream {
        return Ok(UpstreamPlan::Run {
            reason: format!("reinstalling official Punktfunk {target} (--force-upstream)"),
            target_version: target.to_string(),
            required: true,
        });
    }

    let Some(installed_raw) = installed_upstream_version else {
        return Ok(UpstreamPlan::Skip {
            reason: "existing Punktfunk install detected; applying overlay (use --force-upstream to refresh official drivers and tray)".into(),
        });
    };

    let Some(installed) = parse_semver(installed_raw) else {
        return Ok(UpstreamPlan::Skip {
            reason: format!(
                "existing Punktfunk install ({installed_raw}) detected; applying overlay"
            ),
        });
    };
    let Some(want) = parse_semver(target) else {
        return Ok(UpstreamPlan::Skip {
            reason: "applying overlay".into(),
        });
    };

    if installed < want {
        Ok(UpstreamPlan::Run {
            reason: format!(
                "upgrading official Punktfunk drivers and tray ({installed_raw} -> {target})"
            ),
            target_version: target.to_string(),
            required: false,
        })
    } else {
        Ok(UpstreamPlan::Skip {
            reason: format!(
                "official Punktfunk {installed_raw} already meets baseline {target}"
            ),
        })
    }
}

/// Resolve the official upstream Windows x64 installer metadata for `target_version`.
///
/// Prefers SHA-256-pinned metadata embedded at CI pack time; otherwise fetches and verifies the
/// Ed25519-signed upstream stable manifest using `pf-update-check`'s pinned keys.
pub fn resolve_upstream_meta(
    embedded: Option<&UpstreamInstallerMeta>,
    target_version: &str,
) -> Result<UpstreamInstallerMeta> {
    if let Some(meta) = embedded
        && meta.version == target_version
        && meta.url.starts_with("https://")
        && is_valid_sha256(&meta.sha256)
    {
        return Ok(meta.clone());
    }
    fetch_verified_upstream_meta(target_version)
}

/// Fetch and Ed25519-verify the official upstream stable manifest for `target_version`.
pub fn fetch_verified_upstream_meta(target_version: &str) -> Result<UpstreamInstallerMeta> {
    let keys = pf_update_check::pinned_keys();
    let base = pf_update_check::feed::feed_base();
    let manifest = pf_update_check::feed::fetch_manifest_blocking(
        &base,
        "stable",
        &keys,
        "ptfenhanced-host-updater",
    )
    .map_err(|e| anyhow::anyhow!("fetch verified upstream manifest: {e}"))?;

    if manifest.version != target_version {
        bail!(
            "upstream stable feed is at {} (this build targets {})",
            manifest.version,
            target_version
        );
    }

    let asset = manifest
        .windows_host
        .context("upstream stable manifest has no windows_host x64 installer")?;
    if !asset.url.starts_with("https://") || !is_valid_sha256(&asset.sha256) {
        bail!("upstream manifest windows_host asset has invalid URL or SHA-256");
    }
    Ok(UpstreamInstallerMeta {
        version: manifest.version,
        url: asset.url,
        sha256: asset.sha256.to_ascii_lowercase(),
    })
}

/// Download the official upstream installer to `dest` and verify its SHA-256 digest.
pub fn download_and_verify_installer(
    meta: &UpstreamInstallerMeta,
    dest: &Path,
    log: &mut Logger,
) -> Result<()> {
    if !meta.url.starts_with("https://") {
        bail!("refusing non-HTTPS upstream installer URL: {}", meta.url);
    }
    if !is_valid_sha256(&meta.sha256) {
        bail!("invalid upstream installer SHA-256 in metadata");
    }

    log.info(&format!(
        "Downloading official Punktfunk {} installer...",
        meta.version
    ));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .max_redirects(6)
        .user_agent("ptfenhanced-host-updater")
        .build()
        .into();

    let resp = agent
        .get(&meta.url)
        .call()
        .with_context(|| format!("download upstream installer {}", meta.url))?;

    let total: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());

    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create download dir {}", parent.display()))?;
    }

    let part = dest.with_extension("exe.part");
    let download_result: Result<String> = (|| {
        let mut out = File::create(&part)
            .with_context(|| format!("create staging file {}", part.display()))?;
        let mut reader = resp.into_body().into_reader();
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut received: u64 = 0;
        let mut last_bucket: u64 = 0;

        loop {
            let n = reader.read(&mut buf).context("read upstream installer body")?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .context("write upstream installer file")?;
            hasher.update(&buf[..n]);
            received += n as u64;
            if let Some(t) = total
                && t > 0
            {
                let pct = (received * 100) / t;
                let bucket = pct / 20;
                if bucket > last_bucket {
                    last_bucket = bucket;
                    log.info(&format!(
                        "  {pct}% ({:.1} / {:.1} MB)",
                        received as f64 / (1024.0 * 1024.0),
                        t as f64 / (1024.0 * 1024.0)
                    ));
                }
            }
        }
        out.sync_all().context("flush upstream installer file")?;
        if let Some(t) = total
            && received != t
        {
            bail!("upstream installer download truncated ({received} of {t} bytes)");
        }
        Ok(hex_lower(&hasher.finalize()))
    })();

    let got_sha = match download_result {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
    };

    if !got_sha.eq_ignore_ascii_case(&meta.sha256) {
        let _ = fs::remove_file(&part);
        bail!(
            "upstream installer SHA-256 mismatch (got {got_sha}, expected {})",
            meta.sha256
        );
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&part, dest)
        .with_context(|| format!("finalize upstream installer {}", dest.display()))?;
    log.info("Verified official upstream installer SHA-256.");
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_upstream_baseline_version() {
        assert_eq!(
            target_upstream_version("0.49.0-ptfenhanced.1"),
            Some("0.49.0".into())
        );
        assert_eq!(
            target_upstream_version("v0.49.0-ptfenhanced"),
            Some("0.49.0".into())
        );
        assert_eq!(
            target_upstream_version("0.49.0-ci-587271f"),
            Some("0.49.0".into())
        );
        assert_eq!(target_upstream_version("invalid"), None);
    }

    #[test]
    fn plans_fresh_upgrade_and_current_installs() {
        // Fresh machine always requires upstream install.
        assert_eq!(
            plan_upstream(false, None, Some("0.49.0"), false, false).unwrap(),
            UpstreamPlan::Run {
                reason: "fresh install (installing official Punktfunk 0.49.0 first)".into(),
                target_version: "0.49.0".into(),
                required: true,
            }
        );

        // Fresh machine with --skip-upstream fails clearly.
        assert!(plan_upstream(false, None, Some("0.49.0"), false, true).is_err());

        // Existing 0.48.0 upgrades to 0.49.0 (non-fatal if offline).
        assert_eq!(
            plan_upstream(true, Some("0.48.0"), Some("0.49.0"), false, false).unwrap(),
            UpstreamPlan::Run {
                reason: "upgrading official Punktfunk drivers and tray (0.48.0 -> 0.49.0)".into(),
                target_version: "0.49.0".into(),
                required: false,
            }
        );

        // Existing 0.49.0 skips upstream download.
        assert!(matches!(
            plan_upstream(true, Some("0.49.0"), Some("0.49.0"), false, false).unwrap(),
            UpstreamPlan::Skip { .. }
        ));

        // --force-upstream runs even when already at 0.49.0.
        assert_eq!(
            plan_upstream(true, Some("0.49.0"), Some("0.49.0"), true, false).unwrap(),
            UpstreamPlan::Run {
                reason: "reinstalling official Punktfunk 0.49.0 (--force-upstream)".into(),
                target_version: "0.49.0".into(),
                required: true,
            }
        );
    }

    #[test]
    fn prefers_matching_embedded_upstream_metadata() {
        let embedded = UpstreamInstallerMeta {
            version: "0.49.0".into(),
            url: "https://git.unom.io/unom/punktfunk/releases/download/v0.49.0/punktfunk-host-setup-0.49.0.exe".into(),
            sha256: "a".repeat(64),
        };
        let got = resolve_upstream_meta(Some(&embedded), "0.49.0").unwrap();
        assert_eq!(got, embedded);
    }
}
