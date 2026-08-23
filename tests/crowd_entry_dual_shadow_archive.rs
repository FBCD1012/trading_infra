use trading_system::crowd_entry::dual_shadow_archive::{
    ArchivedDualShadowRuntimeStateV1, DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION,
    DUAL_SHADOW_STATE_VERSION, DualShadowStateV1,
};

#[test]
fn historical_dual_shadow_runtime_state_remains_readable() {
    let raw = format!(
        r#"{{
          "schema_version":"{DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION}",
          "state":{{
            "schema_version":"{DUAL_SHADOW_STATE_VERSION}",
            "opportunity":null,
            "v5_first_ready":null,
            "v6_first_ready":null,
            "comparison":null
          }}
        }}"#
    );

    let archived: ArchivedDualShadowRuntimeStateV1 = serde_json::from_str(&raw).unwrap();
    assert_eq!(archived.schema_version, DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION);
    assert_eq!(archived.state, DualShadowStateV1::default());
}
