//! PTFEnhanced GitHub Releases update feed (`66Leo66/PTFEnhanced`).
//!
//! Fetches the latest release manifest without relying on the rate-limited GitHub REST API:
//! tries the static `ptfenhanced-release.json` release asset first, then the `releases/latest`
//! redirect + `SHA256SUMS.txt`, then the REST API, and finally public GitHub download mirrors.

use super::manifest::{Manifest, WindowsHostAsset};
use pf_update_check::FeedError;
use serde::Deserialize;
use std::time::Duration;

const REPO: &str = "66Leo66/PTFEnhanced";
const STATIC_MANIFEST_URL: &str =
    "https://github.com/66Leo66/PTFEnhanced/releases/latest/download/ptfenhanced-release.json";
const RELEASES_LATEST_URL: &str = "https://github.com/66Leo66/PTFEnhanced/releases/latest";
const DEFAULT_RELEASE_API: &str =
    "https://api.github.com/repos/66Leo66/PTFEnhanced/releases/latest";
const RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/66Leo66/PTFEnhanced/releases/download/";
pub(crate) const RELEASES_PAGE_URL: &str =
    "https://github.com/66Leo66/PTFEnhanced/releases/latest";

const DEFAULT_GITHUB_MIRRORS: [&str; 3] = [
    "https://gh-proxy.com/",
    "https://ghfast.top/",
    "https://hk.gh-proxy.com/",
];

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
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    sha256: Option<String>,
}

fn custom_update_url() -> Option<String> {
    std::env::var("PTF_ENHANCED_UPDATE_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Configured GitHub mirror prefixes, from `PTF_ENHANCED_GITHUB_MIRRORS` or defaults.
/// Set `PTF_ENHANCED_GITHUB_MIRRORS=none` to disable mirror fallbacks.
pub(crate) fn configured_mirrors() -> Vec<String> {
    if let Ok(raw) = std::env::var("PTF_ENHANCED_GITHUB_MIRRORS") {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("off")
            || trimmed == "0"
        {
            return Vec::new();
        }
        let parsed: Vec<String> = trimmed
            .split(',')
            .filter_map(|part| normalize_mirror_prefix(part))
            .collect();
        if !parsed.is_empty() {
            return parsed;
        }
    }
    DEFAULT_GITHUB_MIRRORS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn normalize_mirror_prefix(raw: &str) -> Option<String> {
    let s = raw.trim();
    if !s.starts_with("https://") {
        return None;
    }
    if s.ends_with('/') {
        Some(s.to_string())
    } else {
        Some(format!("{s}/"))
    }
}

/// Ordered download URLs for an asset: direct GitHub first, then mirrors for release URLs.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn download_candidates(direct_url: &str) -> Vec<String> {
    download_candidates_with_mirrors(direct_url, &configured_mirrors())
}

fn download_candidates_with_mirrors(direct_url: &str, mirrors: &[String]) -> Vec<String> {
    let mut urls = vec![direct_url.to_string()];
    if direct_url.starts_with(RELEASE_DOWNLOAD_PREFIX) {
        for mirror in mirrors {
            urls.push(format!("{mirror}{direct_url}"));
        }
    }
    urls
}

fn build_agent(user_agent: &str, max_redirects: u32) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(12)))
        .timeout_global(Some(Duration::from_secs(25)))
        .max_redirects(max_redirects)
        .user_agent(user_agent)
        .build()
        .into()
}

/// Blocking fetch of the latest PTFEnhanced release manifest with rate-limit-free fallbacks.
pub(crate) fn fetch_latest_manifest_blocking(
    channel: &str,
    user_agent: &str,
) -> Result<Manifest, FeedError> {
    let agent = build_agent(user_agent, 6);

    if let Some(override_url) = custom_update_url() {
        return fetch_json_manifest(&agent, &override_url, channel, None);
    }

    let mut errors: Vec<String> = Vec::new();

    // 1. Direct static manifest asset on github.com (no api.github.com 60/hr rate limit).
    match fetch_json_manifest(&agent, STATIC_MANIFEST_URL, channel, None) {
        Ok(m) => return Ok(m),
        Err(e) => errors.push(format!("static manifest: {e}")),
    }

    // 2. Direct github.com/releases/latest redirect + SHA256SUMS.txt (works on older releases).
    match fetch_via_latest_redirect(user_agent, &agent, channel) {
        Ok(m) => return Ok(m),
        Err(e) => errors.push(format!("latest redirect: {e}")),
    }

    // 3. GitHub REST API fallback.
    match fetch_json_manifest(&agent, DEFAULT_RELEASE_API, channel, None) {
        Ok(m) => return Ok(m),
        Err(e) => errors.push(format!("GitHub API: {e}")),
    }

    // 4. Mirror fallbacks for the static manifest when direct GitHub is blocked or 403s.
    for mirror in configured_mirrors() {
        let mirrored_url = format!("{mirror}{STATIC_MANIFEST_URL}");
        match fetch_json_manifest(&agent, &mirrored_url, channel, Some(&mirror)) {
            Ok(m) => {
                tracing::info!(mirror = %mirror, version = %m.version, "update check succeeded via mirror");
                return Ok(m);
            }
            Err(e) => errors.push(format!("mirror {mirror}: {e}")),
        }
    }

    Err(FeedError::Failed(errors.join("; ")))
}

fn fetch_json_manifest(
    agent: &ureq::Agent,
    url: &str,
    channel: &str,
    mirror_prefix: Option<&str>,
) -> Result<Manifest, FeedError> {
    let mut req = agent.get(url);
    if url.contains("api.github.com") {
        req = req
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
    }
    let resp = req.call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => FeedError::NotPublished,
        ureq::Error::StatusCode(code) => FeedError::Failed(format!("HTTP {code}")),
        other => FeedError::Failed(format!("request: {other}")),
    })?;

    let body = resp
        .into_body()
        .with_config()
        .limit(MAX_API_BYTES as u64)
        .read_to_vec()
        .map_err(|e| FeedError::Failed(format!("read release metadata: {e}")))?;

    let release: GitHubRelease = serde_json::from_slice(&body)
        .map_err(|e| FeedError::Failed(format!("parse release JSON: {e}")))?;

    // Static manifests already embed each asset's sha256; REST API responses need SHA256SUMS.txt.
    let needs_sums = release
        .assets
        .iter()
        .find(|a| is_windows_updater_asset(&a.name))
        .is_some_and(|a| a.sha256.as_deref().is_none_or(|h| !is_valid_sha256(h)));

    let sums_text = if needs_sums {
        if let Some(sums_asset) = release
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        {
            if !sums_asset.browser_download_url.starts_with("https://") {
                return Err(FeedError::Failed("SHA256SUMS.txt url must be https".into()));
            }
            let sums_url = match mirror_prefix {
                Some(m) if sums_asset.browser_download_url.starts_with(RELEASE_DOWNLOAD_PREFIX) => {
                    format!("{m}{}", sums_asset.browser_download_url)
                }
                _ => sums_asset.browser_download_url.clone(),
            };
            Some(fetch_sums_text(agent, &sums_url)?)
        } else {
            None
        }
    } else {
        None
    };

    manifest_from_release(release, sums_text.as_deref(), channel)
}

fn fetch_via_latest_redirect(
    user_agent: &str,
    agent: &ureq::Agent,
    channel: &str,
) -> Result<Manifest, FeedError> {
    let no_redirect = build_agent(user_agent, 0);
    let resp = no_redirect
        .get(RELEASES_LATEST_URL)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => FeedError::NotPublished,
            ureq::Error::StatusCode(code) => FeedError::Failed(format!("HTTP {code}")),
            other => FeedError::Failed(format!("redirect check: {other}")),
        })?;

    let location = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| FeedError::Failed("missing redirect Location header".into()))?;
    let tag = extract_tag_from_redirect(location)
        .ok_or_else(|| FeedError::Failed(format!("unexpected redirect target: {location}")))?;

    let sums_url = format!("https://github.com/{REPO}/releases/download/{tag}/SHA256SUMS.txt");
    let sums_resp = agent.get(&sums_url).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => FeedError::NotPublished,
        ureq::Error::StatusCode(code) => FeedError::Failed(format!("SHA256SUMS.txt HTTP {code}")),
        other => FeedError::Failed(format!("fetch SHA256SUMS.txt: {other}")),
    })?;
    let last_modified = sums_resp
        .headers()
        .get("last-modified")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = sums_resp
        .into_body()
        .with_config()
        .limit(MAX_SUMS_BYTES as u64)
        .read_to_vec()
        .map_err(|e| FeedError::Failed(format!("read SHA256SUMS.txt: {e}")))?;
    let sums_text = String::from_utf8_lossy(&bytes).into_owned();

    manifest_from_tag_and_sums(&tag, &sums_text, last_modified.as_deref(), channel)
}

fn fetch_sums_text(agent: &ureq::Agent, url: &str) -> Result<String, FeedError> {
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| FeedError::Failed(format!("fetch SHA256SUMS.txt: {e}")))?;
    let bytes = resp
        .into_body()
        .with_config()
        .limit(MAX_SUMS_BYTES as u64)
        .read_to_vec()
        .map_err(|e| FeedError::Failed(format!("read SHA256SUMS.txt: {e}")))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn is_windows_updater_asset(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with(UPDATER_PREFIX) && lower.ends_with(".exe")
}

fn is_valid_sha256(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Extract the tag name from a GitHub `/releases/tag/<tag>` redirect location.
pub(crate) fn extract_tag_from_redirect(location: &str) -> Option<String> {
    let marker = "/releases/tag/";
    let idx = location.find(marker)?;
    let rest = &location[idx + marker.len()..];
    let tag = rest.split(['?', '#', '/']).next()?.trim();
    if tag.is_empty() || tag.len() > 64 {
        return None;
    }
    Some(tag.to_string())
}

fn manifest_from_tag_and_sums(
    tag: &str,
    sums_text: &str,
    last_modified: Option<&str>,
    channel: &str,
) -> Result<Manifest, FeedError> {
    let version = tag
        .trim()
        .strip_prefix('v')
        .or_else(|| tag.trim().strip_prefix('V'))
        .unwrap_or(tag.trim())
        .to_string();
    if version.is_empty() || version.len() > 64 {
        return Err(FeedError::Failed("release tag is empty or invalid".into()));
    }

    let published_unix = last_modified
        .and_then(parse_http_date_unix)
        .unwrap_or_else(crate::clock::unix_secs_u64)
        .max(1);

    let windows_host = find_sha256sums_matching(sums_text, is_windows_updater_asset).map(
        |(filename, sha256)| WindowsHostAsset {
            url: format!("https://github.com/{REPO}/releases/download/{tag}/{filename}"),
            sha256,
            authenticode_sha256: Vec::new(),
            authenticode_subject: String::new(),
            min_os: String::new(),
        },
    );

    Ok(Manifest {
        schema: 1,
        channel: channel.to_string(),
        serial: published_unix,
        published_at: last_modified.unwrap_or_default().to_string(),
        version,
        notes_url: format!("https://github.com/{REPO}/releases/tag/{tag}"),
        ci_run: None,
        commit: None,
        windows_host,
        windows_host_arm64: None,
        macos_host_arm64: None,
    })
}

fn manifest_from_release(
    release: GitHubRelease,
    sums_text: Option<&str>,
    channel: &str,
) -> Result<Manifest, FeedError> {
    let tag = release.tag_name.trim();
    let version = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag)
        .to_string();
    if version.is_empty() || version.len() > 64 {
        return Err(FeedError::Failed(
            "release tag_name is empty or invalid".into(),
        ));
    }

    let serial = parse_rfc3339_unix(&release.published_at)
        .unwrap_or(1)
        .max(1);

    let windows_host = release
        .assets
        .iter()
        .find(|a| is_windows_updater_asset(&a.name))
        .and_then(|asset| {
            let url = if asset.browser_download_url.starts_with("https://") {
                asset.browser_download_url.clone()
            } else {
                format!("https://github.com/{REPO}/releases/download/{tag}/{}", asset.name)
            };
            let sha256 = asset
                .sha256
                .as_deref()
                .filter(|h| is_valid_sha256(h))
                .map(|h| h.to_ascii_lowercase())
                .or_else(|| sums_text.and_then(|s| parse_sha256sums_entry(s, &asset.name)))?;
            Some(WindowsHostAsset {
                url,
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
            format!("https://github.com/{REPO}/releases/tag/{tag}")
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
    find_sha256sums_matching(text, |base| base.eq_ignore_ascii_case(filename)).map(|(_, h)| h)
}

fn find_sha256sums_matching<F: Fn(&str) -> bool>(text: &str, pred: F) -> Option<(String, String)> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if is_valid_sha256(hash) && pred(base) {
            return Some((base.to_string(), hash.to_ascii_lowercase()));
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
    let s = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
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

fn civil_to_unix(year: i64, month: u32, day: u32, hour: u64, min: u64, sec: u64) -> Option<u64> {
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
    civil_to_unix(year, month, day, hour, min, sec)
}

/// Minimal IMF-fixdate parser (`Sun, 13 Dec 2026 10:05:51 GMT`) for HTTP `Last-Modified`.
fn parse_http_date_unix(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 6 {
        return None;
    }
    let day: u32 = parts[1].parse().ok()?;
    let month: u32 = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[3].parse().ok()?;
    let mut hms = parts[4].split(':');
    let hour: u64 = hms.next()?.parse().ok()?;
    let min: u64 = hms.next()?.parse().ok()?;
    let sec: u64 = hms.next()?.parse().ok()?;
    civil_to_unix(year, month, day, hour, min, sec)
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
        assert!(ptf_version_is_newer("0.49.0-ptfenhanced", "0.48.0-ptfenhanced.13"));
        assert!(ptf_version_is_newer("0.49.0-ptfenhanced.1", "0.49.0-ptfenhanced"));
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
                sha256: None,
            }],
        };
        let m = manifest_from_release(release, Some(&sums), "stable").unwrap();
        assert_eq!(m.version, "0.48.0-ptfenhanced.5");
        assert!(m.serial > 1_700_000_000);
        let win = m.windows_host.expect("windows updater asset");
        assert_eq!(win.sha256, hex);
    }

    #[test]
    fn parses_static_manifest_with_embedded_sha256() {
        let hex = "c".repeat(64);
        let release = GitHubRelease {
            tag_name: "v0.49.0-ptfenhanced.1".into(),
            html_url: "https://github.com/66Leo66/PTFEnhanced/releases/tag/v0.49.0-ptfenhanced.1"
                .into(),
            published_at: "2026-12-13T11:00:00Z".into(),
            assets: vec![GitHubAsset {
                name: "ptfenhanced-host-updater-win-x64-0.49.0-ptfenhanced.1.exe".into(),
                browser_download_url: String::new(),
                sha256: Some(hex.clone()),
            }],
        };
        let m = manifest_from_release(release, None, "stable").unwrap();
        assert_eq!(m.version, "0.49.0-ptfenhanced.1");
        let win = m.windows_host.expect("windows updater asset");
        assert_eq!(win.sha256, hex);
        assert_eq!(
            win.url,
            "https://github.com/66Leo66/PTFEnhanced/releases/download/v0.49.0-ptfenhanced.1/ptfenhanced-host-updater-win-x64-0.49.0-ptfenhanced.1.exe"
        );
    }

    #[test]
    fn parses_redirect_tag_and_sums_without_api() {
        let tag = extract_tag_from_redirect(
            "https://github.com/66Leo66/PTFEnhanced/releases/tag/v0.49.0-ptfenhanced",
        )
        .unwrap();
        assert_eq!(tag, "v0.49.0-ptfenhanced");
        let hex = "d".repeat(64);
        let sums = format!("{hex}  ptfenhanced-host-updater-win-x64-0.49.0-ptfenhanced.exe\n");
        let m = manifest_from_tag_and_sums(
            &tag,
            &sums,
            Some("Sun, 13 Dec 2026 10:05:51 GMT"),
            "stable",
        )
        .unwrap();
        assert_eq!(m.version, "0.49.0-ptfenhanced");
        assert_eq!(m.serial, parse_rfc3339_unix("2026-12-13T10:05:51Z").unwrap());
        let win = m.windows_host.expect("windows updater asset");
        assert_eq!(win.sha256, hex);
        assert!(win.url.ends_with("/v0.49.0-ptfenhanced/ptfenhanced-host-updater-win-x64-0.49.0-ptfenhanced.exe"));
    }

    #[test]
    fn builds_mirror_candidates_for_release_downloads() {
        let direct = "https://github.com/66Leo66/PTFEnhanced/releases/download/v0.49.0-ptfenhanced/ptfenhanced-host-updater-win-x64-0.49.0-ptfenhanced.exe";
        let urls = download_candidates_with_mirrors(
            direct,
            &["https://gh-proxy.com/".into(), "https://ghfast.top/".into()],
        );
        assert_eq!(urls.len(), 3);
        assert_eq!(urls[0], direct);
        assert_eq!(urls[1], format!("https://gh-proxy.com/{direct}"));
        assert_eq!(urls[2], format!("https://ghfast.top/{direct}"));
    }
}
