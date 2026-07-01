//! Application-level field encryption using XChaCha20-Poly1305.
//!
//! Sensitive content fields (episodes, facts, core memories, brain notes) are
//! encrypted at rest when `encryption_key` is set in config or `MNEMOS_KEY` is set
//! in the environment.  The on-disk format is `"enc:<hex(24-byte-nonce || ciphertext)>"`.
//! Values without that prefix are returned as-is, so existing plaintext rows and
//! newly-encrypted rows coexist in the same DB (gradual migration).

use chacha20poly1305::{
    aead::{Aead, AeadCore, KeyInit, OsRng},
    Key, XChaCha20Poly1305, XNonce,
};

use crate::error::{Error, Result};

const ENC_PREFIX: &str = "enc:";
const NONCE_LEN: usize = 24; // XChaCha20 uses a 192-bit (24-byte) nonce

/// Field-level cipher. Clone copies only the 32-byte key — cheap.
#[derive(Clone)]
pub struct Cipher {
    key: [u8; 32],
}

impl Cipher {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }

    /// Parse a 64-hex-char string into a Cipher.
    pub fn from_hex(hex_key: &str) -> Result<Self> {
        let hex_key = hex_key.trim();
        if hex_key.len() != 64 {
            return Err(Error::Other(format!(
                "encryption key must be 64 hex chars (32 bytes), got {}",
                hex_key.len()
            )));
        }
        let mut key = [0u8; 32];
        hex::decode_to_slice(hex_key, &mut key)
            .map_err(|e| Error::Other(format!("invalid key hex: {e}")))?;
        Ok(Self::new(key))
    }

    fn aead(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(Key::from_slice(&self.key))
    }

    /// Encrypt `plaintext` → `"enc:<hex(nonce ++ ciphertext)>"`.
    pub fn encrypt(&self, plaintext: &str) -> String {
        let aead = self.aead();
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let ct = aead
            .encrypt(&nonce, plaintext.as_bytes())
            .expect("XChaCha20-Poly1305 encrypt is infallible with a valid key");
        let mut blob = nonce.as_slice().to_vec(); // 24 bytes
        blob.extend_from_slice(&ct); // n + 16 bytes (tag)
        format!("{ENC_PREFIX}{}", hex::encode(blob))
    }

    /// Decrypt an `"enc:<hex>"` value. Errors on wrong key or corrupt data.
    pub fn decrypt(&self, encoded: &str) -> Result<String> {
        let hex_data = encoded
            .strip_prefix(ENC_PREFIX)
            .ok_or_else(|| Error::Other("missing 'enc:' prefix".into()))?;
        let bytes = hex::decode(hex_data).map_err(|e| Error::Other(format!("hex decode: {e}")))?;
        if bytes.len() < NONCE_LEN + 16 {
            return Err(Error::Other(format!(
                "ciphertext too short ({} bytes)",
                bytes.len()
            )));
        }
        let nonce = XNonce::from_slice(&bytes[..NONCE_LEN]);
        let plaintext = self
            .aead()
            .decrypt(nonce, &bytes[NONCE_LEN..])
            .map_err(|_| Error::Other("AEAD auth failed — wrong key or corrupt data".into()))?;
        String::from_utf8(plaintext).map_err(|e| Error::Other(format!("utf8: {e}")))
    }

    /// Decrypt if the value carries the `"enc:"` prefix; return as-is otherwise.
    /// Supports transparent coexistence of plaintext and encrypted rows.
    pub fn decrypt_maybe(&self, s: &str) -> String {
        if s.starts_with(ENC_PREFIX) {
            self.decrypt(s).unwrap_or_else(|e| {
                tracing::warn!("cipher: decryption failed: {e}");
                s.to_string()
            })
        } else {
            s.to_string()
        }
    }

    pub fn is_encrypted(s: &str) -> bool {
        s.starts_with(ENC_PREFIX)
    }

    /// Generate a cryptographically random 32-byte key as 64 lowercase hex chars.
    pub fn generate_key() -> String {
        let key = XChaCha20Poly1305::generate_key(&mut OsRng);
        hex::encode(key.as_slice())
    }
}
