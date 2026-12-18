//! Device identity.
//!
//! A device owns exactly one 32-byte master seed. Everything else is derived
//! from it with HKDF-SHA256:
//!
//! * an `Ed25519` key pair used to sign the handshake transcript,
//! * an `X25519` key pair used for the key agreement.
//!
//! Deriving both from a single seed means there is exactly one secret to
//! store, back up and protect.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::crypto::base32;
use crate::crypto::error::{CryptoError, Result};

/// Length of the master seed in bytes.
pub const MASTER_SEED_LEN: usize = 32;

/// Length of a device identifier in characters.
pub const DEVICE_ID_LEN: usize = 32;

/// HKDF salt used for every derivation in this crate.
pub(crate) const DERIVATION_SALT: &[u8] = b"cosync-v1";

/// The long-term identity of a device.
#[derive(Clone)]
pub struct DeviceIdentity {
    master_seed: [u8; MASTER_SEED_LEN],
    signing: SigningKey,
    agreement: StaticSecret,
    agreement_private: [u8; 32],
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print key material, not even in a panic message.
        f.debug_struct("DeviceIdentity")
            .field("device_id", &self.device_id())
            .finish_non_exhaustive()
    }
}

impl DeviceIdentity {
    /// Creates a fresh identity from operating system randomness.
    ///
    /// # Errors
    ///
    /// Returns [`CryptoError::RandomnessUnavailable`] when the system random
    /// number generator cannot be read.
    pub fn generate() -> Result<Self> {
        let mut seed = [0u8; MASTER_SEED_LEN];
        getrandom::fill(&mut seed).map_err(|_| CryptoError::RandomnessUnavailable)?;
        Ok(Self::from_seed(seed))
    }

    /// Recreates an identity from a stored master seed.
    #[must_use]
    pub fn from_seed(seed: [u8; MASTER_SEED_LEN]) -> Self {
        let signing_seed = derive(&seed, b"ed25519 signing key");
        let agreement_seed = derive(&seed, b"x25519 agreement key");

        Self {
            master_seed: seed,
            signing: SigningKey::from_bytes(&signing_seed),
            agreement: StaticSecret::from(agreement_seed),
            agreement_private: agreement_seed,
        }
    }

    /// The master seed. Treat this as a secret.
    #[must_use]
    pub fn master_seed(&self) -> &[u8; MASTER_SEED_LEN] {
        &self.master_seed
    }

    /// The public half of the Ed25519 signing key.
    #[must_use]
    pub fn signing_public(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }

    /// The public half of the X25519 agreement key.
    #[must_use]
    pub fn agreement_public(&self) -> [u8; 32] {
        PublicKey::from(&self.agreement).to_bytes()
    }

    /// The stable identifier of this device.
    ///
    /// It is the first 32 characters of the Base32 encoding of
    /// `SHA-256(ed25519_public_key)`, which is 160 bits of entropy and
    /// independent of the device name.
    #[must_use]
    pub fn device_id(&self) -> String {
        device_id_for(&self.signing_public())
    }

    /// Derives the secret a pair of devices shares.
    ///
    /// The secret is what the relay sessions are built on: the topic they
    /// talk on and the key their hellos are sealed with both come from it,
    /// and the relay never learns it.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer key is degenerate.
    pub fn pair_secret(
        &self,
        peer_agreement_public: &[u8; 32],
    ) -> Result<crate::crypto::wan::PairSecret> {
        crate::crypto::wan::derive_pair_secret(&self.agreement_private, peer_agreement_public)
    }

    /// Signs a message with the Ed25519 key.
    #[must_use]
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing.sign(message).to_bytes()
    }

    /// Verifies a signature made by the given Ed25519 public key.
    ///
    /// # Errors
    ///
    /// Returns [`CryptoError::InvalidPublicKey`] when the key is not a valid
    /// curve point and [`CryptoError::InvalidSignature`] when the signature
    /// does not verify.
    pub fn verify(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> Result<()> {
        let verifying_key =
            VerifyingKey::from_bytes(public_key).map_err(|_| CryptoError::InvalidPublicKey)?;
        let signature = Signature::from_bytes(signature);

        verifying_key
            .verify_strict(message, &signature)
            .map_err(|_| CryptoError::InvalidSignature)
    }

    /// Performs the static Diffie-Hellman step against a peer key.
    ///
    /// # Errors
    ///
    /// Returns an error when the peer key is degenerate or the shared secret
    /// would be all zeroes.
    pub(crate) fn agree(&self, peer_public: &[u8; 32]) -> Result<[u8; 32]> {
        let peer = PublicKey::from(*peer_public);
        let shared = self.agreement.diffie_hellman(&peer).to_bytes();

        // A peer that supplies a low order point would force the shared
        // secret to zero and destroy forward secrecy. The all-zero result is
        // the only reachable degenerate value, so rejecting it is sufficient.
        if shared.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidPublicKey);
        }

        Ok(shared)
    }
}

/// Derives the device identifier belonging to an Ed25519 public key.
///
/// The identifier is a pure function of the signing key, so a peer cannot
/// claim an identifier that does not belong to the key it presents.
#[must_use]
pub fn device_id_for(signing_public: &[u8; 32]) -> String {
    let digest = Sha256::digest(signing_public);
    let encoded = base32::encode(&digest).unwrap_or_default();
    encoded[..DEVICE_ID_LEN].to_owned()
}

/// Derives 32 bytes from the master seed and a purpose label.
pub(crate) fn derive(seed: &[u8; MASTER_SEED_LEN], info: &[u8]) -> [u8; 32] {
    let hkdf = hkdf::Hkdf::<Sha256>::new(Some(DERIVATION_SALT), seed);
    let mut output = [0u8; 32];
    // A 32 byte output for a SHA-256 based HKDF is always valid.
    hkdf.expand(info, &mut output)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    output
}

/// Derives an arbitrary length output from an input keying material.
pub(crate) fn derive_with(ikm: &[u8], salt: &[u8], info: &[u8], output: &mut [u8]) -> Result<()> {
    let hkdf = hkdf::Hkdf::<Sha256>::new(Some(salt), ikm);
    hkdf.expand(info, output)
        .map_err(|e| CryptoError::KeyDerivation(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_stable_and_32_characters() {
        let identity = DeviceIdentity::from_seed([0x42; 32]);
        let id = identity.device_id();

        assert_eq!(id.len(), DEVICE_ID_LEN);
        assert!(id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        assert_eq!(identity.device_id(), id, "must be deterministic");
    }

    #[test]
    fn different_seeds_give_different_ids() {
        let a = DeviceIdentity::from_seed([0x01; 32]);
        let b = DeviceIdentity::from_seed([0x02; 32]);
        assert_ne!(a.device_id(), b.device_id());
        assert_ne!(a.agreement_public(), b.agreement_public());
        assert_ne!(a.signing_public(), b.signing_public());
    }

    #[test]
    fn same_seed_gives_the_same_keys() {
        let a = DeviceIdentity::from_seed([0x07; 32]);
        let b = DeviceIdentity::from_seed([0x07; 32]);
        assert_eq!(a.signing_public(), b.signing_public());
        assert_eq!(a.agreement_public(), b.agreement_public());
    }

    #[test]
    fn signatures_verify_and_tampering_is_detected() {
        let identity = DeviceIdentity::from_seed([0x11; 32]);
        let message = b"the transcript";

        let signature = identity.sign(message);
        DeviceIdentity::verify(&identity.signing_public(), message, &signature)
            .expect("valid signature");

        let mut tampered = signature;
        tampered[0] ^= 0x01;
        assert_eq!(
            DeviceIdentity::verify(&identity.signing_public(), message, &tampered),
            Err(CryptoError::InvalidSignature)
        );

        assert_eq!(
            DeviceIdentity::verify(&identity.signing_public(), b"other message", &signature),
            Err(CryptoError::InvalidSignature)
        );
    }

    #[test]
    fn agreement_is_symmetric() {
        let a = DeviceIdentity::from_seed([0x21; 32]);
        let b = DeviceIdentity::from_seed([0x22; 32]);

        let ab = a.agree(&b.agreement_public()).expect("agrees");
        let ba = b.agree(&a.agreement_public()).expect("agrees");

        assert_eq!(ab, ba, "Diffie-Hellman must be symmetric");
    }

    #[test]
    fn degenerate_peer_key_is_rejected() {
        let identity = DeviceIdentity::from_seed([0x31; 32]);
        // The all-zero u-coordinate is a low order point.
        assert_eq!(
            identity.agree(&[0u8; 32]),
            Err(CryptoError::InvalidPublicKey)
        );
    }

    #[test]
    fn generate_produces_a_usable_identity() {
        let identity = DeviceIdentity::generate().expect("system randomness");
        assert_eq!(identity.device_id().len(), DEVICE_ID_LEN);
    }

    #[test]
    fn debug_output_does_not_leak_key_material() {
        let identity = DeviceIdentity::from_seed([0x99; 32]);
        let rendered = format!("{identity:?}");

        assert!(rendered.contains(&identity.device_id()));
        assert!(!rendered.contains("99"), "must not print the seed");
    }
}
