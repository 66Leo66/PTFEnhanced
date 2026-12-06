//! PTFEnhanced GitHub Releases update feed (`66Leo66/PTFEnhanced`).
//!
//! Fetches the latest release JSON and its `SHA256SUMS.txt` asset over HTTPS, binds the
//! Windows overlay updater executable to its SHA-256 digest, and compares PTFEnhanced
//! version strings (`M.m.p-ptfenhanced.N`).

use super::manifest::{Manifest, WindowsHostAsset};
use pf_update_check::FeedError;
use serde::Deserialize;
use std::time::Duration;

const DEFAULT_RELEASE_API: &str =
    "https://api.github.com/repos/66Leo66/PTFEnhanced/releases/latest";
pub(crate) const RELEASES_PAGE_URL: &str =
    "https://github.com/66Leo66/PTFEnhanced/releases/latest";

const MAX_API_BYTES: usize = 256 * 1024;
const MAX_SUMS_BYTES: usize = 64 * 1024;
const UPDATER_PREFIX: &str = "ptfenhanced-host-updater-win-x64-";

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

fn api_url() -> String {
    std::env::var("PTF_ENHANCED_UPDATE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASE_API.to_string())
}

/// Blocking fetch of the latest PTFEnhanced GitHub Release and its `SHA256SUMS.txt`.
pub(crate) fn fetch_latest_manifest_blocking(
    channel: &str,
    user_agent: &str,
) -> Result<Manifest, FeedError> {
    let url = api_url();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(30)))
        .max_redirects(5)
        .user_agent(user_agent)
        .build()
        .into();

    let resp = agent
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => FeedError::NotPublished,
            ureq::Error::StatusCode(code) => {
                FeedError::Failed(format!("GitHub releases returned HTTP {code}"))
            }
            other => FeedError::Failed(format!("fetch GitHub releases: {other}")),
        })?;

    let body = resp
        .into_body()
        .with_config()
        .limit(MAX_API_BYTES as u64)
        .read_to_vec()
        .map_err(|e| FeedError::Failed(format!("read GitHub releases body: {e}")))?;

    let release: GitHubRelease = serde_json::from_slice(&body)
        .map_err(|e| FeedError::Failed(format!("parse GitHub release JSON: {e}")))?;

    let sums_text = if let Some(sums_asset) = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
    {
        if !sums_asset.browser_download_url.starts_with("https://") {
            return Err(FeedError::Failed("SHA256SUMS.txt url must be https".into()));
        }
        let s_resp = agent
            .get(&sums_asset.browser_download_url)
            .call()
            .map_err(|e| FeedError::Failed(format!("fetch SHA256SUMS.txt: {e}")))?;
        let bytes = s_resp
            .into_body()
            .with_config()
            .limit(MAX_SUMS_BYTES as u64)
            .read_to_vec()
            .map_err(|e| FeedError::Failed(format!("read SHA256SUMS.txt: {e}")))?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    };

    manifest_from_release(release, sums_text.as_deref(), channel)
}

fn manifest_from_release(
    release: GitHubRelease,
    sums_text: Option<&str>,
    channel: &str,
) -> Result<Manifest, FeedError> {
    let version = release
        .tag_name
        .trim()
        .strip_prefix('v')
        .unwrap_or(release.tag_name.trim())
        .to_string();
    if version.is_empty() || version.len() > 64 {
        return Err(FeedError::Failed("release tag_name is empty or invalid".into()));
    }

    let serial = parse_rfc3339_unix(&release.published_at).unwrap_or(1).max(1);

    let windows_host = release
        .assets
        .iter()
        .find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.starts_with(UPDATER_PREFIX) && lower.ends_with(".exe")
        })
        .and_then(|asset| {
            if !asset.browser_download_url.starts_with("https://") {
                return None;
            }
            let sha256 = sums_text.and_then(|s| parse_sha256sums_entry(s, &asset.name))?;
            Some(WindowsHostAsset {
                url: asset.browser_download_url.clone(),
                sha256,
                authenticode_sha256: Vec::new(),
                authenticode_subject: String::new(),
                min_os: String::new(),
            })
        });

    Ok(Manifest {
        schema: 1,
        channel: channel.to_string(),
        serial,
        published_at: release.published_at,
        version,
        notes_url: if release.html_url.starts_with("https://") {
            release.html_url
        } else {
            RELEASES_PAGE_URL.to_string()
        },
        ci_run: None,
        commit: None,
        windows_host,
        windows_host_arm64: None,
        macos_host_arm64: None,
    })
}

/// Match `<64-hex>  <filename>` or `<64-hex> *<filename>` in `SHA256SUMS.txt`.
pub(crate) fn parse_sha256sums_entry(text: &str, filename: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && base.eq_ignore_ascii_case(filename)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// True when `version` carries the `-ptfenhanced` fork tag.
pub(crate) fn is_ptf_version(version: &str) -> bool {
    version
        .trim()
        .to_ascii_lowercase()
        .contains("-ptfenhanced")
}

/// Parse `(major, minor, patch, ptf_rev)` where `0.48.0` → `None`,
/// `0.48.0-ptfenhanced` → `Some(0)`, `0.48.0-ptfenhanced.5` → `Some(5)`.
fn parse_ptf_version(raw: &str) -> Option<((u64, u64, u64), Option<u64>)> {
    let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let (core, suffix) = match s.split_once('-') {
        Some((c, rest)) => (c, Some(rest)),
        None => (s, None),
    };
    let mut nums = core.split('.');
    let major: u64 = nums.next()?.parse().ok()?;
    let minor: u64 = nums.next()?.parse().ok()?;
    let patch: u64 = nums.next()?.parse().ok()?;
    if nums.next().is_some() {
        return None;
    }

    let ptf_rev = suffix.and_then(|suf| {
        let lower = suf.to_ascii_lowercase();
        let rest = lower.strip_prefix("ptfenhanced")?;
        if rest.is_empty() {
            Some(0)
        } else if let Some(num_part) = rest.strip_prefix('.') {
            let digits: String = num_part.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u64>().ok()
        } else {
            None
        }
    });

    Some(((major, minor, patch), ptf_rev))
}

/// Compare two PTFEnhanced release version strings. Unparseable pairs never flag an update.
pub(crate) fn ptf_version_is_newer(candidate: &str, current: &str) -> bool {
    let (Some((cb, cr)), Some((kb, kr))) =
        (parse_ptf_version(candidate), parse_ptf_version(current))
    else {
        return false;
    };
    if cb != kb {
        return cb > kb;
    }
    cr > kr
}

/// Minimal UTC RFC-3339 parser (`YYYY-MM-DDTHH:MM:SSZ`) for release serial timestamps.
fn parse_rfc3339_unix(s: &str) -> Option<u64> {
    let b = s.trim().as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b't') {
        return None;
    }
    let year: i64 = std::str::from_utf8(&b[0..4]).ok()?.parse().ok()?;
    let month: u32 = std::str::from_utf8(&b[5..7]).ok()?.parse().ok()?;
    let day: u32 = std::str::from_utf8(&b[8..10]).ok()?.parse().ok()?;
    let hour: u64 = std::str::from_utf8(&b[11..13]).ok()?.parse().ok()?;
    let min: u64 = std::str::from_utf8(&b[14..16]).ok()?.parse().ok()?;
    let sec: u64 = std::str::from_utf8(&b[17..19]).ok()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Howard Hinnant's civil-from-days inverse (UTC days since 1970-01-01).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    if days < 0 {
        return None;
    }
    Some((days as u64) * 86_400 + hour * 3600 + min * 60 + sec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_ptfenhanced_versions_accurately() {
        assert!(ptf_version_is_newer("0.48.0-ptfenhanced", "0.48.0"));
        assert!(ptf_version_is_newer("0.48.0-ptfenhanced.1", "0.48.0-ptfenhanced"));
        assert!(ptf_version_is_newer("0.48.0-ptfenhanced.5", "0.48.0-ptfenhanced.4"));
        assert!(ptf_version_is_newer("0.48.0-ptfenhanced.10", "0.48.0-ptfenhanced.9"));
        assert!(ptf_version_is_newer("0.49.0-ptfenhanced.1", "0.48.0-ptfenhanced.9"));
        assert!(!ptf_version_is_newer("0.48.0-ptfenhanced.5", "0.48.0-ptfenhanced.5"));
        assert!(!ptf_version_is_newer("0.48.0-ptfenhanced.4", "0.48.0-ptfenhanced.5"));
        assert!(!ptf_version_is_newer("garbage", "0.48.0-ptfenhanced.4"));
    }

    #[test]
    fn parses_sha256sums_and_builds_manifest() {
        let hex = "a".repeat(64);
        let sums = format!(
            "{hex}  ptfenhanced-host-updater-win-x64-0.48.0-ptfenhanced.5.exe\n\
             {}  ptfenhanced-android-arm64-v8a-0.48.0-ptfenhanced.5.apk\n",
            "b".repeat(64)
        );
        let release = GitHubRelease {
            tag_name: "v0.48.0-ptfenhanced.5".into(),
            html_url: "https://github.com/66Leo66/PTFEnhanced/releases/tag/v0.48.0-ptfenhanced.5"
                .into(),
            published_at: "2026-12-06T12:00:00Z".into(),
            assets: vec![GitHubAsset {
                name: "ptfenhanced-host-updater-win-x64-0.48.0-ptfenhanced.5.exe".into(),
                browser_download_url: "https://github.com/66Leo66/PTFEnhanced/releases/download/v0.48.0-ptfenhanced.5/ptfenhanced-host-updater-win-x64-0.48.0-ptfenhanced.5.exe".into(),
            }],
        };
        let m = manifest_from_release(release, Some(&sums), "stable").unwrap();
        assert_eq!(m.version, "0.48.0-ptfenhanced.5");
        assert!(m.serial > 1_700_000_000);
        let win = m.windows_host.expect("windows updater asset");
        assert_eq!(win.sha256, hex);
    }
}
