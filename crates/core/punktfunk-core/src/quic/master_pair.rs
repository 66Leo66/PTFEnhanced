//! Master-password SPAKE2 pairing messages, credential TTL math, and live stream policy controls.

use crate::quic::HELLO_NAME_MAX;

/// Conservative default wire MTU when streaming through an EasyTier `no_tun` tunnel.
pub const EASYTIER_DEFAULT_WIRE_MTU: u16 = 1240;

/// Minimum and maximum configurable EasyTier wire MTU bounds.
pub const EASYTIER_MIN_WIRE_MTU: u16 = 1200;
pub const EASYTIER_MAX_WIRE_MTU: u16 = 1280;

/// Bandwidth control mode carried in [`StreamPolicy`].
pub const BANDWIDTH_MODE_AUTO: u8 = 0;
pub const BANDWIDTH_MODE_FIXED: u8 = 1;

/// `client -> host`: begin master-password SPAKE2 pairing.
///
/// `requested_ttl_secs == 0` requests a non-expiring credential.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MasterPairInit {
    pub name: String,
    pub requested_ttl_secs: u64,
    pub device_key: Vec<u8>,
}

impl MasterPairInit {
    pub fn bounded(&self) -> bool {
        self.name.len() <= HELLO_NAME_MAX && self.device_key.len() <= 256
    }
}

/// `host -> client`: Argon2id KDF parameters and host SPAKE2 share.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MasterPairParams {
    pub salt: [u8; 16],
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub spake_b: Vec<u8>,
}

/// `client -> host`: client SPAKE2 share and key-confirmation MAC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MasterPairProof {
    pub spake_a: Vec<u8>,
    pub confirm: [u8; 32],
}

/// `host -> client`: outcome of master-password pairing.
///
/// `expires_unix == 0` indicates a non-expiring credential. When `ok` is `true`,
/// `confirm` carries the host's SPAKE2 confirmation MAC for mutual authentication.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MasterPairResult {
    pub ok: bool,
    pub expires_unix: i64,
    pub confirm: [u8; 32],
    pub retry_after_secs: u32,
}

/// `client -> host`: live adaptive streaming preferences without changing display topology.
///
/// - `max_fps == 0`: native host refresh rate.
/// - `scale_pct == 0`: automatic DRS scaling; otherwise `50`, `75`, or `100`.
/// - `bandwidth_mode`: `0` = Auto (ABR + DRS), `1` = Fixed (`target_kbps`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamPolicy {
    pub max_fps: u32,
    pub scale_pct: u8,
    pub bandwidth_mode: u8,
    pub target_kbps: u32,
}

impl StreamPolicy {
    pub fn valid(&self) -> bool {
        matches!(self.scale_pct, 0 | 50 | 75 | 100)
            && matches!(
                self.bandwidth_mode,
                BANDWIDTH_MODE_AUTO | BANDWIDTH_MODE_FIXED
            )
            && self.max_fps <= 480
            && (self.bandwidth_mode != BANDWIDTH_MODE_FIXED || self.target_kbps != 0)
    }

    pub fn fixed_kbps(self) -> Option<u32> {
        (self.bandwidth_mode == BANDWIDTH_MODE_FIXED).then_some(self.target_kbps)
    }
}

/// Compute effective expiration timestamp from client request and host policy ceiling.
///
/// `None` in either argument means no expiration / no host upper bound.
pub fn compute_effective_expiry(
    now_unix: i64,
    requested_ttl_secs: Option<u64>,
    host_max_ttl_secs: Option<u64>,
) -> Option<i64> {
    let effective_ttl = match (requested_ttl_secs, host_max_ttl_secs) {
        (Some(req), Some(max)) => Some(req.min(max)),
        (Some(req), None) => Some(req),
        (None, Some(max)) => Some(max),
        (None, None) => None,
    };
    effective_ttl.map(|ttl| {
        let clamped = i64::try_from(ttl).unwrap_or(i64::MAX / 2);
        now_unix.saturating_add(clamped)
    })
}

/// Outcome returned to clients on successful master-password pairing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MasterPairOutcome {
    pub host_fingerprint: [u8; 32],
    pub expires_unix: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_expiry_clamps_to_host_max_and_preserves_no_expire() {
        let now = 1_700_000_000i64;
        assert_eq!(compute_effective_expiry(now, None, None), None);
        assert_eq!(
            compute_effective_expiry(now, None, Some(86_400)),
            Some(now + 86_400)
        );
        assert_eq!(
            compute_effective_expiry(now, Some(3_600), Some(86_400)),
            Some(now + 3_600)
        );
        assert_eq!(
            compute_effective_expiry(now, Some(604_800), Some(86_400)),
            Some(now + 86_400)
        );
        assert_eq!(
            compute_effective_expiry(now, Some(604_800), None),
            Some(now + 604_800)
        );
    }

    #[test]
    fn stream_policy_validation_rejects_bad_scales_and_modes() {
        assert!(!StreamPolicy {
            bandwidth_mode: BANDWIDTH_MODE_FIXED,
            ..Default::default()
        }
        .valid());
        assert!(StreamPolicy {
            max_fps: 60,
            scale_pct: 75,
            bandwidth_mode: BANDWIDTH_MODE_AUTO,
            target_kbps: 20_000,
        }
        .valid());
        assert!(!StreamPolicy {
            max_fps: 60,
            scale_pct: 60,
            bandwidth_mode: BANDWIDTH_MODE_AUTO,
            target_kbps: 0,
        }
        .valid());
        assert!(!StreamPolicy {
            max_fps: 60,
            scale_pct: 100,
            bandwidth_mode: 2,
            target_kbps: 0,
        }
        .valid());
    }
}
