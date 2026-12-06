//! Host master-password verifier store (Argon2id) and exponential-backoff auth limiter.
//!
//! Plaintext passwords are never written to disk: only a random 16-byte salt, Argon2id cost
//! parameters, and the 32-byte derived SPAKE2 verifier key are persisted with owner-only
//! permissions (`0600`). Rotating the master password never revokes existing paired credentials.

use anyhow::{Context, Result};
use punktfunk_core::quic::pake::{
    derive_master_key, MASTER_KDF_M_COST, MASTER_KDF_P_COST, MASTER_KDF_T_COST,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FILE_NAME: &str = "master-password.json";

/// Failure count before first 60 s lockout.
const LOCKOUT_THRESHOLD: u32 = 5;
/// Base lockout duration after [`LOCKOUT_THRESHOLD`] failures.
const BASE_LOCKOUT_SECS: u64 = 60;
/// Maximum lockout cap (15 minutes).
const MAX_LOCKOUT_SECS: u64 = 15 * 60;

/// On-disk master-password policy and Argon2id verifier.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MasterPasswordFile {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub max_credential_ttl_secs: Option<u64>,
    #[serde(default = "default_true")]
    pub web_pin_pairing_enabled: bool,
    #[serde(default)]
    pub salt_hex: Option<String>,
    #[serde(default = "default_m_cost")]
    pub m_cost: u32,
    #[serde(default = "default_t_cost")]
    pub t_cost: u32,
    #[serde(default = "default_p_cost")]
    pub p_cost: u32,
    #[serde(default)]
    pub verifier_hex: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_m_cost() -> u32 {
    MASTER_KDF_M_COST
}
fn default_t_cost() -> u32 {
    MASTER_KDF_T_COST
}
fn default_p_cost() -> u32 {
    MASTER_KDF_P_COST
}

impl Default for MasterPasswordFile {
    fn default() -> Self {
        Self {
            enabled: false,
            max_credential_ttl_secs: None,
            web_pin_pairing_enabled: true,
            salt_hex: None,
            m_cost: MASTER_KDF_M_COST,
            t_cost: MASTER_KDF_T_COST,
            p_cost: MASTER_KDF_P_COST,
            verifier_hex: None,
        }
    }
}

/// Public API / status view — never exposes salt or verifier bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterPasswordStatus {
    pub enabled: bool,
    pub configured: bool,
    pub max_credential_ttl_secs: Option<u64>,
    pub web_pin_pairing_enabled: bool,
}

/// Decoded verifier ready for SPAKE2 role B.
#[derive(Clone)]
pub struct ActiveVerifier {
    pub salt: [u8; 16],
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub key: [u8; 32],
    pub max_credential_ttl_secs: Option<u64>,
}

#[derive(Clone, Debug)]
struct LimiterEntry {
    failures: u32,
    locked_until: Option<Instant>,
}

/// Exponential backoff brute-force protection keyed by `(IP, client_fp)`.
#[derive(Default)]
pub struct MasterAuthLimiter {
    entries: Mutex<HashMap<(IpAddr, String), LimiterEntry>>,
}

impl MasterAuthLimiter {
    /// Returns `Ok(())` if the caller may attempt auth, or `Err(retry_after_secs)` while locked out.
    pub fn check(&self, ip: IpAddr, client_fp: &str) -> std::result::Result<(), u32> {
        self.check_at(ip, client_fp, Instant::now())
    }

    fn check_at(&self, ip: IpAddr, client_fp: &str, now: Instant) -> std::result::Result<(), u32> {
        let map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get(&(ip, client_fp.to_ascii_lowercase())) {
            if let Some(until) = entry.locked_until {
                if until > now {
                    let secs = until.saturating_duration_since(now).as_secs().max(1);
                    return Err(u32::try_from(secs).unwrap_or(u32::MAX));
                }
            }
        }
        Ok(())
    }

    /// Record a failed password attempt and return any newly imposed lockout seconds (`0` if none).
    pub fn record_failure(&self, ip: IpAddr, client_fp: &str) -> u32 {
        self.record_failure_at(ip, client_fp, Instant::now())
    }

    fn record_failure_at(&self, ip: IpAddr, client_fp: &str, now: Instant) -> u32 {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 4096 {
            map.retain(|_, v| v.locked_until.is_some_and(|u| u > now));
        }
        let entry = map
            .entry((ip, client_fp.to_ascii_lowercase()))
            .or_insert(LimiterEntry {
                failures: 0,
                locked_until: None,
            });
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= LOCKOUT_THRESHOLD {
            let exp = (entry.failures - LOCKOUT_THRESHOLD).min(10);
            let secs = (BASE_LOCKOUT_SECS.saturating_mul(1u64 << exp)).min(MAX_LOCKOUT_SECS);
            entry.locked_until = Some(now + Duration::from_secs(secs));
            secs as u32
        } else {
            0
        }
    }

    /// Clear failure history after a successful authentication.
    pub fn record_success(&self, ip: IpAddr, client_fp: &str) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&(ip, client_fp.to_ascii_lowercase()));
    }
}

struct StoreInner {
    cfg: MasterPasswordFile,
    mtime: Option<std::time::SystemTime>,
}

/// Thread-safe master password store persisted under `<config-dir>/master-password.json`.
pub struct MasterPasswordStore {
    path: PathBuf,
    state: Mutex<StoreInner>,
    limiter: MasterAuthLimiter,
}

impl MasterPasswordStore {
    pub fn default_path() -> PathBuf {
        pf_paths::config_dir().join(FILE_NAME)
    }

    pub fn open_default() -> Self {
        Self::open(Self::default_path())
    }

    pub fn open(path: PathBuf) -> Self {
        let mut cfg = load_file(&path).unwrap_or_default();
        apply_env_overrides(&mut cfg, &path);
        let mtime = file_mtime(&path);
        Self {
            path,
            state: Mutex::new(StoreInner { cfg, mtime }),
            limiter: MasterAuthLimiter::default(),
        }
    }

    pub fn limiter(&self) -> &MasterAuthLimiter {
        &self.limiter
    }

    fn locked_fresh(&self) -> std::sync::MutexGuard<'_, StoreInner> {
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let disk_mtime = file_mtime(&self.path);
        if disk_mtime != inner.mtime {
            if let Some(fresh) = load_file(&self.path) {
                inner.cfg = fresh;
                inner.mtime = disk_mtime;
            }
        }
        inner
    }

    pub fn status(&self) -> MasterPasswordStatus {
        let inner = self.locked_fresh();
        let cfg = &inner.cfg;
        MasterPasswordStatus {
            enabled: cfg.enabled,
            configured: cfg.salt_hex.is_some() && cfg.verifier_hex.is_some(),
            max_credential_ttl_secs: cfg.max_credential_ttl_secs,
            web_pin_pairing_enabled: cfg.web_pin_pairing_enabled,
        }
    }

    pub fn web_pin_pairing_enabled(&self) -> bool {
        self.locked_fresh().cfg.web_pin_pairing_enabled
    }

    pub fn master_password_enabled(&self) -> bool {
        let inner = self.locked_fresh();
        let cfg = &inner.cfg;
        cfg.enabled && cfg.salt_hex.is_some() && cfg.verifier_hex.is_some()
    }

    /// Return the active Argon2id-derived verifier if master-password pairing is enabled and configured.
    pub fn active_verifier(&self) -> Option<ActiveVerifier> {
        let inner = self.locked_fresh();
        let cfg = &inner.cfg;
        if !cfg.enabled {
            return None;
        }
        let salt_bytes = hex::decode(cfg.salt_hex.as_deref()?).ok()?;
        let key_bytes = hex::decode(cfg.verifier_hex.as_deref()?).ok()?;
        let salt: [u8; 16] = salt_bytes.try_into().ok()?;
        let key: [u8; 32] = key_bytes.try_into().ok()?;
        Some(ActiveVerifier {
            salt,
            m_cost: cfg.m_cost,
            t_cost: cfg.t_cost,
            p_cost: cfg.p_cost,
            key,
            max_credential_ttl_secs: cfg.max_credential_ttl_secs,
        })
    }

    /// Set or rotate the master password and update policy. Never revokes existing credentials.
    pub fn set_password(
        &self,
        password: &str,
        enabled: bool,
        max_credential_ttl_secs: Option<u64>,
        web_pin_pairing_enabled: Option<bool>,
    ) -> Result<MasterPasswordStatus> {
        if password.len() < 6 {
            anyhow::bail!("master password must be at least 6 characters");
        }
        let mut salt = [0u8; 16];
        rand::rng().fill_bytes(&mut salt);
        let key = derive_master_key(
            password,
            &salt,
            MASTER_KDF_M_COST,
            MASTER_KDF_T_COST,
            MASTER_KDF_P_COST,
        )
        .map_err(|e| anyhow::anyhow!("derive master password verifier: {e}"))?;

        let mut inner = self.locked_fresh();
        let mut next = inner.cfg.clone();
        next.enabled = enabled;
        next.max_credential_ttl_secs = max_credential_ttl_secs;
        if let Some(pin) = web_pin_pairing_enabled {
            next.web_pin_pairing_enabled = pin;
        }
        next.salt_hex = Some(hex::encode(salt));
        next.m_cost = MASTER_KDF_M_COST;
        next.t_cost = MASTER_KDF_T_COST;
        next.p_cost = MASTER_KDF_P_COST;
        next.verifier_hex = Some(hex::encode(key));
        save_file(&self.path, &next)?;
        inner.cfg = next;
        inner.mtime = file_mtime(&self.path);
        Ok(MasterPasswordStatus {
            enabled: inner.cfg.enabled,
            configured: true,
            max_credential_ttl_secs: inner.cfg.max_credential_ttl_secs,
            web_pin_pairing_enabled: inner.cfg.web_pin_pairing_enabled,
        })
    }

    /// Update policy flags without changing the stored verifier.
    pub fn update_policy(
        &self,
        enabled: Option<bool>,
        max_credential_ttl_secs: Option<Option<u64>>,
        web_pin_pairing_enabled: Option<bool>,
    ) -> Result<MasterPasswordStatus> {
        let mut inner = self.locked_fresh();
        let mut next = inner.cfg.clone();
        if let Some(on) = enabled {
            if on && (next.salt_hex.is_none() || next.verifier_hex.is_none()) {
                anyhow::bail!("set a master password before enabling it");
            }
            next.enabled = on;
        }
        if let Some(ttl) = max_credential_ttl_secs {
            next.max_credential_ttl_secs = ttl;
        }
        if let Some(pin) = web_pin_pairing_enabled {
            next.web_pin_pairing_enabled = pin;
        }
        save_file(&self.path, &next)?;
        inner.cfg = next;
        inner.mtime = file_mtime(&self.path);
        Ok(MasterPasswordStatus {
            enabled: inner.cfg.enabled,
            configured: inner.cfg.salt_hex.is_some() && inner.cfg.verifier_hex.is_some(),
            max_credential_ttl_secs: inner.cfg.max_credential_ttl_secs,
            web_pin_pairing_enabled: inner.cfg.web_pin_pairing_enabled,
        })
    }

    /// Disable master-password pairing and wipe the stored verifier.
    pub fn clear(&self) -> Result<MasterPasswordStatus> {
        let mut inner = self.locked_fresh();
        let mut next = inner.cfg.clone();
        next.enabled = false;
        next.salt_hex = None;
        next.verifier_hex = None;
        save_file(&self.path, &next)?;
        inner.cfg = next;
        inner.mtime = file_mtime(&self.path);
        Ok(MasterPasswordStatus {
            enabled: false,
            configured: false,
            max_credential_ttl_secs: inner.cfg.max_credential_ttl_secs,
            web_pin_pairing_enabled: inner.cfg.web_pin_pairing_enabled,
        })
    }
}

fn file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

fn load_file(path: &Path) -> Option<MasterPasswordFile> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_file(path: &Path, cfg: &MasterPasswordFile) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(cfg).context("encode master-password.json")?;
    pf_paths::replace_secret_file(path, &bytes).context("write master-password.json")?;
    Ok(())
}

fn env_bool(name: &str) -> Option<bool> {
    let raw = std::env::var(name).ok()?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

static ENV_MASTER_PASSWORD: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Captures `PUNKTFUNK_MASTER_PASSWORD` at process start before `take_env_credentials` scrubs it
/// so spawned games and hooks never inherit the secret.
pub fn adopt_env_password(pwd: Option<String>) {
    let _ = ENV_MASTER_PASSWORD.set(pwd);
}

fn apply_env_overrides(cfg: &mut MasterPasswordFile, path: &Path) {
    let adopted = ENV_MASTER_PASSWORD
        .get()
        .and_then(|o| o.clone())
        .or_else(|| std::env::var("PUNKTFUNK_MASTER_PASSWORD").ok());
    if let Some(pwd) = adopted {
        if !pwd.is_empty() {
            let mut salt = [0u8; 16];
            rand::rng().fill_bytes(&mut salt);
            if let Ok(key) = derive_master_key(
                &pwd,
                &salt,
                MASTER_KDF_M_COST,
                MASTER_KDF_T_COST,
                MASTER_KDF_P_COST,
            ) {
                cfg.salt_hex = Some(hex::encode(salt));
                cfg.m_cost = MASTER_KDF_M_COST;
                cfg.t_cost = MASTER_KDF_T_COST;
                cfg.p_cost = MASTER_KDF_P_COST;
                cfg.verifier_hex = Some(hex::encode(key));
                cfg.enabled = true;
                let _ = save_file(path, cfg);
            }
        }
    }
    if let Some(on) = env_bool("PUNKTFUNK_MASTER_PASSWORD_ENABLED") {
        cfg.enabled = on;
    }
    if let Ok(raw) = std::env::var("PUNKTFUNK_MAX_CREDENTIAL_TTL_SECS") {
        if let Ok(secs) = raw.trim().parse::<u64>() {
            cfg.max_credential_ttl_secs = (secs > 0).then_some(secs);
        }
    }
    if let Some(pin) = env_bool("PUNKTFUNK_WEB_PIN_PAIRING_ENABLED") {
        cfg.web_pin_pairing_enabled = pin;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::RngExt;
    use std::net::Ipv4Addr;

    #[test]
    fn limiter_enforces_exponential_backoff_and_resets_on_success() {
        let limiter = MasterAuthLimiter::default();
        let ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
        let fp = "aabbccdd";
        let t0 = Instant::now();

        for i in 0..4 {
            assert!(limiter.check_at(ip, fp, t0).is_ok());
            assert_eq!(limiter.record_failure_at(ip, fp, t0), 0, "attempt {i}");
        }
        // 5th failure triggers 60 s lockout.
        assert_eq!(limiter.record_failure_at(ip, fp, t0), 60);
        assert!(limiter.check_at(ip, fp, t0 + Duration::from_secs(10)).is_err());
        assert!(limiter.check_at(ip, fp, t0 + Duration::from_secs(61)).is_ok());

        // 6th failure escalates to 120 s.
        assert_eq!(
            limiter.record_failure_at(ip, fp, t0 + Duration::from_secs(61)),
            120
        );
        // Success resets lockout.
        limiter.record_success(ip, fp);
        assert!(limiter.check_at(ip, fp, t0 + Duration::from_secs(62)).is_ok());
    }

    #[test]
    fn store_persists_argon2id_verifier_without_plaintext() {
        let dir = std::env::temp_dir().join(format!(
            "pf-master-pwd-test-{}",
            rand::rng().random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        let store = MasterPasswordStore::open(path.clone());
        assert!(!store.master_password_enabled());

        let secret = "S3cr3t-Office-Pass!";
        let status = store
            .set_password(secret, true, Some(86_400), Some(false))
            .unwrap();
        assert!(status.enabled && status.configured);
        assert_eq!(status.max_credential_ttl_secs, Some(86_400));
        assert!(!status.web_pin_pairing_enabled);

        // Plaintext password must never appear on disk.
        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(!disk.contains(secret));

        let v = store.active_verifier().expect("active verifier");
        let recomputed = derive_master_key(secret, &v.salt, v.m_cost, v.t_cost, v.p_cost).unwrap();
        assert_eq!(recomputed, v.key);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
