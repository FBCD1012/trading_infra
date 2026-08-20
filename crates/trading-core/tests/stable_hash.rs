use trading_core::stable_hash::{StableFnv1a64, fnv1a64, fnv1a64_hex};

#[test]
fn fnv1a64_preserves_the_existing_identity_wire_contract() {
    assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(fnv1a64_hex(b"foobar"), "85944171f73967e8");
}

#[test]
fn incremental_fnv1a64_matches_the_same_concatenated_bytes() {
    let mut hash = StableFnv1a64::new();
    hash.update(b"crowd-entry");
    hash.update(&[0xff]);
    hash.update(b"artifact-v1");

    assert_eq!(hash.finish(), fnv1a64(b"crowd-entry\xffartifact-v1"));
    assert_eq!(hash.finish_hex(), format!("{:016x}", hash.finish()));
}
