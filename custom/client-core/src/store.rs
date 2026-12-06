//! Persistent client store for host entries, EasyTier TOML profiles, settings, and client mTLS identity.

use crate::model::{ClientConfigData, EasyTierNetworkProfile, HostEntry};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

const CONFIG_FILE: &str = "client-config.json";
const CERT_FILE: &str = "client-identity.cert.pem";
const KEY_FILE: &str = "client-identity.key.pem";

/// Owns the local config directory, JSON state, and persistent ECDSA client identity.
pub struct ClientStore {
    dir: PathBuf,
    data: ClientConfigData,
    identity: (String, String),
}

impl ClientStore {
    /// Resolve default per-user config directory (portable next to binary when `PUNKTFUNK_PORTABLE=1`
    /// or `portable.marker` exists beside the executable).
    pub fn default_dir() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                if std::env::var_os("PUNKTFUNK_PORTABLE").is_some()
                    || parent.join("portable.marker").exists()
                {
                    return parent.join("ptfenhanced-data");
                }
            }
        }
        if let Ok(dir) = std::env::var("APPDATA") {
            return PathBuf::from(dir).join("PunktfunkCustom");
        }
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("punktfunk-custom");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".config/punktfunk-custom");
        }
        PathBuf::from(".punktfunk-custom")
    }

    pub fn open_default() -> Result<Self> {
        Self::open(Self::default_dir())
    }

    pub fn open(dir: PathBuf) -> Result<Self> {
        Self::open_with_device_name(dir, None)
    }

    /// Open store and initialize `settings.device_name` from `default_device_name` on first run
    /// (or if still unset/generic), e.g., Android device model or desktop hostname.
    pub fn open_with_device_name(
        dir: PathBuf,
        default_device_name: Option<&str>,
    ) -> Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        let config_path = dir.join(CONFIG_FILE);
        let existed = config_path.exists();
        let mut data: ClientConfigData = if existed {
            let raw = std::fs::read_to_string(&config_path)
                .with_context(|| format!("read {}", config_path.display()))?;
            serde_json::from_str(&raw).unwrap_or_default()
        } else {
            ClientConfigData::default()
        };
        if let Some(hint) = default_device_name.map(str::trim).filter(|s| !s.is_empty()) {
            let cur = data.settings.device_name.trim();
            if !existed || cur.is_empty() || cur == "PTFEnhanced-Client" {
                data.settings.device_name = hint.to_string();
            }
        }
        let identity = load_or_create_identity(&dir)?;
        let store = Self {
            dir,
            data,
            identity,
        };
        if !existed {
            let _ = store.save();
        }
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn data(&self) -> &ClientConfigData {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut ClientConfigData {
        &mut self.data
    }

    /// Persistent `(cert_pem, key_pem)` client identity used for mTLS and SPAKE2 pairing.
    pub fn identity(&self) -> (&str, &str) {
        (&self.identity.0, &self.identity.1)
    }

    pub fn identity_owned(&self) -> (String, String) {
        self.identity.clone()
    }

    pub fn client_fingerprint_hex(&self) -> Result<String> {
        let fp = punktfunk_core::quic::endpoint::fingerprint_of_pem(&self.identity.0)
            .map_err(|e| anyhow::anyhow!("fingerprint client cert: {e}"))?;
        Ok(hex::encode(fp))
    }

    pub fn save(&self) -> Result<()> {
        let path = self.dir.join(CONFIG_FILE);
        let tmp = self.dir.join(format!("{CONFIG_FILE}.tmp"));
        let bytes = serde_json::to_vec_pretty(&self.data).context("serialize client config")?;
        std::fs::write(&tmp, bytes).with_context(|| format!("write {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("replace {}", path.display()))?;
        Ok(())
    }

    pub fn upsert_host(&mut self, host: HostEntry) -> Result<()> {
        if let Some(existing) = self.data.hosts.iter_mut().find(|h| h.id == host.id) {
            *existing = host;
        } else {
            self.data.hosts.push(host);
        }
        self.save()
    }

    pub fn remove_host(&mut self, host_id: &str) -> Result<bool> {
        let before = self.data.hosts.len();
        self.data.hosts.retain(|h| h.id != host_id);
        let removed = self.data.hosts.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    pub fn host(&self, host_id: &str) -> Option<&HostEntry> {
        self.data.hosts.iter().find(|h| h.id == host_id)
    }

    pub fn host_mut(&mut self, host_id: &str) -> Option<&mut HostEntry> {
        self.data.hosts.iter_mut().find(|h| h.id == host_id)
    }

    pub fn upsert_easytier_profile(&mut self, profile: EasyTierNetworkProfile) -> Result<()> {
        if let Some(existing) = self
            .data
            .easytier_profiles
            .iter_mut()
            .find(|p| p.id == profile.id)
        {
            *existing = profile;
        } else {
            self.data.easytier_profiles.push(profile);
        }
        self.save()
    }

    pub fn remove_easytier_profile(&mut self, profile_id: &str) -> Result<bool> {
        let before = self.data.easytier_profiles.len();
        self.data.easytier_profiles.retain(|p| p.id != profile_id);
        let removed = self.data.easytier_profiles.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    pub fn easytier_profile(&self, profile_id: &str) -> Option<&EasyTierNetworkProfile> {
        self.data
            .easytier_profiles
            .iter()
            .find(|p| p.id == profile_id)
    }
}

fn load_or_create_identity(dir: &Path) -> Result<(String, String)> {
    let cert_path = dir.join(CERT_FILE);
    let key_path = dir.join(KEY_FILE);
    if cert_path.exists() && key_path.exists() {
        let cert = std::fs::read_to_string(&cert_path).context("read client cert")?;
        let key = std::fs::read_to_string(&key_path).context("read client key")?;
        if punktfunk_core::quic::endpoint::fingerprint_of_pem(&cert).is_ok() {
            return Ok((cert, key));
        }
    }
    let (cert, key) = punktfunk_core::quic::endpoint::generate_identity()
        .map_err(|e| anyhow::anyhow!("generate client identity: {e}"))?;
    std::fs::write(&cert_path, &cert).context("write client cert")?;
    std::fs::write(&key_path, &key).context("write client key")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok((cert, key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HostAddress, StreamPrefs, DEFAULT_PUNKTFUNK_PORT};

    #[test]
    fn store_roundtrips_hosts_profiles_and_stable_identity() {
        let dir = std::env::temp_dir().join(format!("pf-custom-store-{}", crate::model::new_id("t")));
        let mut store = ClientStore::open(dir.clone()).unwrap();
        let fp1 = store.client_fingerprint_hex().unwrap();
        assert_eq!(fp1.len(), 64);

        store
            .upsert_host(HostEntry {
                id: "host-1".into(),
                name: "Office-PC".into(),
                pinned_fingerprint: Some("11".repeat(32)),
                credential_expires_at: None,
                last_ttl_choice: crate::model::CredentialTtlChoice::NoExpire,
                addresses: vec![HostAddress::Direct {
                    id: "addr-1".into(),
                    label: Some("LAN".into()),
                    host: "10.0.0.5".into(),
                    port: DEFAULT_PUNKTFUNK_PORT,
                }],
                default_stream_prefs: StreamPrefs::default(),
            })
            .unwrap();

        let reloaded = ClientStore::open(dir.clone()).unwrap();
        assert_eq!(reloaded.client_fingerprint_hex().unwrap(), fp1);
        assert_eq!(reloaded.data().hosts.len(), 1);
        assert_eq!(reloaded.data().hosts[0].name, "Office-PC");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
