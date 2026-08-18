use serde::Serialize;
use trading_infra::process_lock::ExclusiveSentinelLock;
use trading_system::research::oos_kernel::{
    serialized_sha256_prefixed, sha256_hex, sha256_prefixed, sha256_prefixed_parts,
};

#[test]
fn shared_oos_lock_is_exclusive_and_released_on_drop() {
    let root = std::env::temp_dir().join(format!(
        "trading-shared-oos-lock-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("update.lock");

    let first = ExclusiveSentinelLock::acquire(&path, "test update is running").unwrap();
    assert!(ExclusiveSentinelLock::acquire(&path, "test update is running").is_err());
    drop(first);
    assert!(!path.exists());
    ExclusiveSentinelLock::acquire(&path, "test update is running").unwrap();
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn shared_identity_hash_supports_existing_prefixed_and_plain_contracts() {
    #[derive(Serialize)]
    struct Identity<'a> {
        protocol: &'a str,
        cutoff: i64,
    }
    let bytes = br#"{"protocol":"v1","cutoff":42}"#;
    assert_eq!(
        sha256_prefixed(bytes),
        format!("sha256:{}", sha256_hex(bytes))
    );
    assert_eq!(
        serialized_sha256_prefixed(&Identity {
            protocol: "v1",
            cutoff: 42,
        })
        .unwrap(),
        sha256_prefixed(bytes)
    );
}

#[test]
fn shared_identity_hash_preserves_ordered_parts() {
    let parts = [
        b"protocol".as_slice(),
        b":".as_slice(),
        b"cutoff".as_slice(),
    ];
    assert_eq!(
        sha256_prefixed_parts(parts),
        sha256_prefixed(b"protocol:cutoff")
    );
}
