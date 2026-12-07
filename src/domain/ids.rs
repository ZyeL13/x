//! Content hashing uses bytes or explicitly ordered, length-prefixed fields.
use sha2::{Digest, Sha256};

pub fn content_hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}

pub fn ordered_hash(fields: impl IntoIterator<Item = String>) -> String {
    let mut digest = Sha256::new();
    for field in fields {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field.as_bytes());
    }
    format!("{:x}", digest.finalize())
}
