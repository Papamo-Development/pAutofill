//! AES-GCM helpers shared by the SMS, vault and email modules.

use aes_gcm::{
    Aes128Gcm, Aes256Gcm, AesGcm, KeyInit,
    aead::{Aead, consts::U12},
    aes::Aes192,
};

/// The 96-bit nonce every pAutofill format uses.
pub(crate) const NONCE_LEN: usize = 12;
/// The AES-GCM tag length.
pub(crate) const TAG_LEN: usize = 16;

/// Opens AES-GCM with a 128, 192 or 256-bit key, as the `WebCrypto` raw AES-GCM import accepts.
pub(crate) fn open(key: &[u8], nonce: &[u8; NONCE_LEN], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < TAG_LEN {
        return None;
    }
    let nonce = &(*nonce).into();
    match key.len() {
        16 => Aes128Gcm::new_from_slice(key)
            .ok()?
            .decrypt(nonce, sealed)
            .ok(),
        24 => AesGcm::<Aes192, U12>::new_from_slice(key)
            .ok()?
            .decrypt(nonce, sealed)
            .ok(),
        32 => Aes256Gcm::new_from_slice(key)
            .ok()?
            .decrypt(nonce, sealed)
            .ok(),
        _ => None,
    }
}

/// Seals with AES-256-GCM, returning `ciphertext || tag`.
pub(crate) fn seal(key: &[u8; 32], nonce: &[u8; NONCE_LEN], clear: &[u8]) -> Vec<u8> {
    Aes256Gcm::new(&(*key).into())
        .encrypt(&(*nonce).into(), clear)
        .expect("AES-GCM accepts any message under 64 GiB")
}

/// Splits `nonce || ciphertext || tag`.
pub(crate) fn split(bytes: &[u8]) -> Option<(&[u8; NONCE_LEN], &[u8])> {
    if bytes.len() < NONCE_LEN + TAG_LEN {
        return None;
    }
    let (nonce, rest) = bytes.split_at(NONCE_LEN);
    Some((nonce.try_into().ok()?, rest))
}

/// Fresh random bytes from the operating system.
pub(crate) fn random<const N: usize>() -> Result<[u8; N], getrandom::Error> {
    let mut out = [0; N];
    getrandom::fill(&mut out)?;
    Ok(out)
}
