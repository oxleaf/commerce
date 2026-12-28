use hmac::{Hmac, KeyInit, Mac};
use laravel::crypt::Encrypter;
use sha2::Sha256;

pub(super) fn current(email: &str) -> laravel::Result<String> {
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    for_key(email, encrypter.key())
}

pub(crate) fn lookup(email: &str) -> laravel::Result<Vec<String>> {
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    let normalized = email.trim().to_lowercase();
    encrypter
        .keys()
        .map(|key| digest(&normalized, key))
        .collect()
}

pub(crate) fn for_key(email: &str, key: &[u8]) -> laravel::Result<String> {
    digest(&email.trim().to_lowercase(), key)
}

fn digest(normalized: &str, key: &[u8]) -> laravel::Result<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| laravel::Error::msg("Invalid Commerce email indexing key."))?;
    mac.update(b"oxleaf-commerce:order-email-index:v1\0");
    mac.update(normalized.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}
