use serde::Serialize;
use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn sha256_prefixed(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

pub fn sha256_prefixed_parts<'a, I>(parts: I) -> String
where
    I: IntoIterator<Item = &'a [u8]>,
{
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    format!("sha256:{:x}", hasher.finalize())
}

pub fn serialized_sha256_prefixed<T: Serialize + ?Sized>(value: &T) -> anyhow::Result<String> {
    Ok(sha256_prefixed(&serde_json::to_vec(value)?))
}

pub fn canonical_serialized_bytes<T: Clone + Serialize>(
    value: &T,
    normalize: impl FnOnce(&mut T),
) -> anyhow::Result<Vec<u8>> {
    let mut canonical = value.clone();
    normalize(&mut canonical);
    Ok(serde_json::to_vec(&canonical)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;

    #[derive(Clone, Serialize)]
    struct Identity {
        protocol: &'static str,
        identity_sha256: String,
    }

    #[test]
    fn canonical_hashes_clear_self_referential_identity_field() {
        let identity = Identity {
            protocol: "fixed.v1",
            identity_sha256: "ignored".to_string(),
        };
        let canonical = Identity {
            protocol: "fixed.v1",
            identity_sha256: String::new(),
        };

        let bytes = canonical_serialized_bytes(&identity, |value| {
            value.identity_sha256.clear();
        })
        .unwrap();
        assert_eq!(bytes, serde_json::to_vec(&canonical).unwrap());
        assert_eq!(
            sha256_prefixed(&bytes),
            serialized_sha256_prefixed(&canonical).unwrap()
        );
        assert_eq!(
            sha256_hex(&bytes),
            sha256_hex(&serde_json::to_vec(&canonical).unwrap())
        );
    }
}
