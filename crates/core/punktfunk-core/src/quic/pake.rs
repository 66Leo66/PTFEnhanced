//! SPAKE2 for pairing: shared key from the PIN, confirmed against both certificate
//! fingerprints.
//!
//! Identities are the two fingerprints, so the derived key matches only when both
//! sides share the PIN *and* the same two certs. A wrong PIN does not fail
//! [`PairingPake::finish`] — it yields a different key, and the confirmation MACs
//! simply disagree. Tests at the foot pin matching PIN+certs, a wrong PIN, and a
//! MITM with split host certs.
use crate::error::{PunktfunkError, Result};
use hmac::{Hmac, KeyInit, Mac};
use spake2::{Ed25519Group, Identity, Password, Spake2};

/// In-progress SPAKE2 plus the fingerprint transcript for key confirmation.
pub struct PairingPake {
    state: Spake2<Ed25519Group>,
    transcript: Vec<u8>,
}

/// Default Argon2id parameters (19 MiB, 2 iterations, 1 lane) — memory-hard yet fast on mobile.
pub const MASTER_KDF_M_COST: u32 = 19 * 1024;
pub const MASTER_KDF_T_COST: u32 = 2;
pub const MASTER_KDF_P_COST: u32 = 1;

/// Safe client-side bounds for host-supplied Argon2id parameters.
pub const MASTER_KDF_M_MIN: u32 = 4 * 1024;
pub const MASTER_KDF_M_MAX: u32 = 64 * 1024;
pub const MASTER_KDF_T_MAX: u32 = 6;
pub const MASTER_KDF_P_MAX: u32 = 4;

/// Derive a 32-byte Argon2id key from a master password and 16-byte salt.
pub fn derive_master_key(
    password: &str,
    salt: &[u8; 16],
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<[u8; 32]> {
    if !(MASTER_KDF_M_MIN..=MASTER_KDF_M_MAX).contains(&m_cost)
        || !(1..=MASTER_KDF_T_MAX).contains(&t_cost)
        || !(1..=MASTER_KDF_P_MAX).contains(&p_cost)
    {
        return Err(PunktfunkError::InvalidArg("argon2id params out of bounds"));
    }
    let params = argon2::Params::new(m_cost, t_cost, p_cost, Some(32))
        .map_err(|_| PunktfunkError::InvalidArg("argon2id params"))?;
    let a2 = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = [0u8; 32];
    a2.hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|_| PunktfunkError::Crypto)?;
    Ok(out)
}

/// Start the exchange from an arbitrary shared secret byte slice.
pub fn start_bytes(
    is_client: bool,
    secret: &[u8],
    client_fp: &[u8; 32],
    host_fp: &[u8; 32],
) -> (PairingPake, Vec<u8>) {
    let pw = Password::new(secret);
    let id_client = Identity::new(client_fp);
    let id_host = Identity::new(host_fp);
    let (state, msg) = if is_client {
        Spake2::<Ed25519Group>::start_a(&pw, &id_client, &id_host)
    } else {
        Spake2::<Ed25519Group>::start_b(&pw, &id_client, &id_host)
    };
    let mut transcript = Vec::with_capacity(64);
    transcript.extend_from_slice(client_fp);
    transcript.extend_from_slice(host_fp);
    (PairingPake { state, transcript }, msg)
}

/// Start the exchange. `is_client` selects SPAKE2 role A vs B (identities are
/// ordered). Fingerprints are the identities (client: observed TOFU; host: own
/// + client's presented cert).
pub fn start(
    is_client: bool,
    pin: &str,
    client_fp: &[u8; 32],
    host_fp: &[u8; 32],
) -> (PairingPake, Vec<u8>) {
    start_bytes(is_client, pin.as_bytes(), client_fp, host_fp)
}

/// One-direction key-confirmation MAC (`label` is host vs client), keyed by the
/// SPAKE2 shared key and bound to the fingerprint transcript.
fn confirm(key: &[u8], label: &[u8], transcript: &[u8]) -> [u8; 32] {
    let mut mac =
        <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(key).expect("hmac takes any key length");
    mac.update(label);
    mac.update(transcript);
    mac.finalize().into_bytes().into()
}

/// Constant-time 32-byte compare. Do not replace with `==`.
fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

pub struct Confirmations {
    /// MAC the host sends (client verifies).
    pub host: [u8; 32],
    /// MAC the client sends (host verifies).
    pub client: [u8; 32],
}

impl PairingPake {
    /// Finish SPAKE2 with the peer's message → both confirmation tags. `Err` only
    /// if the peer message is malformed. A wrong PIN yields a *different* key;
    /// the MACs simply will not match.
    pub fn finish(self, peer_msg: &[u8]) -> Result<Confirmations> {
        let key = self
            .state
            .finish(peer_msg)
            .map_err(|_| PunktfunkError::Crypto)?;
        Ok(Confirmations {
            host: confirm(&key, b"punktfunk-pair-host", &self.transcript),
            client: confirm(&key, b"punktfunk-pair-client", &self.transcript),
        })
    }
}

/// Constant-time confirmation-tag compare.
pub fn verify(expected: &[u8; 32], got: &[u8; 32]) -> bool {
    ct_eq(expected, got)
}

#[cfg(test)]
mod tests {
    use crate::quic::pake;

    #[test]
    fn spake2_pairing_agrees_only_on_matching_pin_and_certs() {
        let cfp = [0x11u8; 32];
        let hfp = [0x22u8; 32];

        let (ca, ma) = pake::start(true, "4321", &cfp, &hfp);
        let (cb, mb) = pake::start(false, "4321", &cfp, &hfp);
        let a = ca.finish(&mb).unwrap();
        let b = cb.finish(&ma).unwrap();
        assert!(pake::verify(&a.host, &b.host) && pake::verify(&a.client, &b.client));

        let (ca, ma) = pake::start(true, "0000", &cfp, &hfp);
        let (cb, mb) = pake::start(false, "4321", &cfp, &hfp);
        let a = ca.finish(&mb).unwrap();
        let b = cb.finish(&ma).unwrap();
        assert!(!pake::verify(&a.client, &b.client));

        // Split host certs: right PIN still must not agree.
        let attacker_hfp = [0x33u8; 32];
        let (ca, ma) = pake::start(true, "4321", &cfp, &attacker_hfp);
        let (cb, mb) = pake::start(false, "4321", &cfp, &hfp);
        let a = ca.finish(&mb).unwrap();
        let b = cb.finish(&ma).unwrap();
        assert!(!pake::verify(&a.client, &b.client));
    }
}
