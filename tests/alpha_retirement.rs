use trading_system::{
    alpha::{AlphaRegistry, AlphaRuleId},
    config::Config,
    types::FeatureSnapshot,
};

fn retired_snapshot(root: &std::path::Path, retirement: &str, archived_path: &str) -> Vec<u8> {
    use std::{fs, io::Read};

    let readable_index = root
        .join("docs/refactor/retired")
        .join(retirement)
        .join(archived_path);
    if readable_index.is_file() {
        return fs::read(readable_index).unwrap();
    }

    let expected = format!("docs/refactor/retired/{retirement}/{archived_path}");
    let file =
        fs::File::open(root.join("docs/archive/2026-09-15/historical-documents.tar.gz")).unwrap();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.path().unwrap() == std::path::Path::new(&expected) {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            return bytes;
        }
    }
    panic!("retired snapshot missing from readable index and archive: {expected}");
}

const RETIRED: [&str; 11] = [
    "E3R-LONG",
    "E3R-LONG-PB-CONFIRM",
    "E3R-SHORT",
    "E3R-SHORT-PB-CONFIRM",
    "R2L-HQ-PB-DEEP",
    "R2L-HQ-PB-DEEP-CONFIRM",
    "R2L-HQ-ST-UPPER",
    "R2L-PB-DEEP",
    "R2L-ST-FAR",
    "SSE-LONG-CONT",
    "SSE-SHORT-BREAK",
];

#[test]
fn phase_two_retired_rule_and_default_disable() {
    assert!(AlphaRuleId::R2sStFar.is_retired());
    let config = Config::load("config.yaml").unwrap();
    assert_eq!(
        AlphaRegistry::all_from_config(&config).rule_ids(),
        vec![AlphaRuleId::MsrRevLong]
    );
    assert!(AlphaRegistry::default().rule_ids().is_empty());
}

#[test]
fn phase_two_explicit_offline_baselines_remain_available() {
    let mut config = Config::default();
    config.alpha = Default::default();
    config.alpha.research = vec!["R2S-HQ".into(), "S2C-SHORT-OI-DEPTH-CVD".into()];
    assert_eq!(
        AlphaRegistry::research_from_config(&config).rule_ids(),
        vec![AlphaRuleId::R2sHq, AlphaRuleId::S2cShortOiDepthCvd]
    );
}

#[test]
fn phase_two_archive_is_exact_and_runtime_module_is_removed() {
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let retirement = "2026-09-04-alpha-phase-two";
    let archive = root.join("docs/refactor/retired").join(retirement);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(archive.join("manifest.json")).unwrap()).unwrap();
    for entry in manifest["files"].as_array().unwrap() {
        let bytes = retired_snapshot(root, retirement, entry["archived_path"].as_str().unwrap());
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            entry["sha256"].as_str().unwrap()
        );
    }
    assert!(
        !root
            .join("crates/trading-runtime/src/alpha/rules/r2s_st_far.rs")
            .exists()
    );
    let modules =
        fs::read_to_string(root.join("crates/trading-runtime/src/alpha/rules/mod.rs")).unwrap();
    assert!(!modules.contains("r2s_st_far"));
}

#[test]
fn archive_keeps_exact_sources_and_no_retired_module_is_compiled() {
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let retirement = "2026-08-28-alpha-e3r-r2l-sse";
    let archive = root.join("docs/refactor/retired").join(retirement);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(archive.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["source_commit"],
        "41f219b0db06580d02ea10b4bc31b4ffefca5d8f"
    );
    assert_eq!(
        manifest["retired_rules"].as_array().unwrap().len(),
        RETIRED.len()
    );
    let mut removed = 0;
    for entry in manifest["files"].as_array().unwrap() {
        let bytes = retired_snapshot(root, retirement, entry["archived_path"].as_str().unwrap());
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            entry["sha256"].as_str().unwrap(),
            "checksum mismatch: {entry}"
        );
        if entry["disposition"] == "retired_runtime_implementation" {
            removed += 1;
            assert!(!root.join(entry["original_path"].as_str().unwrap()).exists());
        }
    }
    assert_eq!(removed, 11);
    let modules =
        fs::read_to_string(root.join("crates/trading-runtime/src/alpha/rules/mod.rs")).unwrap();
    for prefix in ["e3r_", "r2l_", "sse_"] {
        assert!(
            !modules.contains(prefix),
            "{prefix} still in runtime module graph"
        );
    }
}

#[test]
fn direct_registry_construction_cannot_reintroduce_retired_rules() {
    use trading_system::alpha::{AlphaCandidate, AlphaContext, AlphaRule, AlphaRuleConfig};
    struct HistoricalRule(AlphaRuleId);
    impl AlphaRule for HistoricalRule {
        fn id(&self) -> AlphaRuleId {
            self.0
        }
        fn config(&self) -> AlphaRuleConfig {
            AlphaRuleConfig::new()
        }
        fn evaluate(&self, _: &AlphaContext<'_>) -> AlphaCandidate {
            panic!("retired evaluator must never run");
        }
    }
    for label in RETIRED.into_iter().chain(["R2S-ST-FAR"]) {
        let registry = AlphaRegistry::new(vec![Box::new(HistoricalRule(label.parse().unwrap()))]);
        assert!(registry.rule_ids().is_empty());
        assert!(
            registry
                .evaluate_candidates(&FeatureSnapshot::default())
                .is_empty()
        );
    }
}

#[test]
fn retired_rules_cannot_be_reactivated_by_any_old_config_layer() {
    for label in RETIRED.into_iter().chain(["R2S-ST-FAR"]) {
        for spelling in [label.to_string(), label.to_lowercase().replace('-', "_")] {
            for layer in 0..4 {
                let mut config = Config::default();
                config.alpha = Default::default();
                let labels = match layer {
                    0 => &mut config.alpha.enabled,
                    1 => &mut config.alpha.live,
                    2 => &mut config.alpha.paper,
                    _ => &mut config.alpha.research,
                };
                labels.push(spelling.clone());
                assert!(
                    config.alpha.active_rule_labels().is_empty(),
                    "active {spelling} layer={layer}"
                );
                assert!(
                    config.alpha.research_rule_labels().is_empty(),
                    "research {spelling}"
                );
                assert_eq!(
                    config.alpha.stage_for_label(&spelling),
                    None,
                    "stage {spelling}"
                );
                assert!(
                    AlphaRegistry::all_from_config(&config)
                        .rule_ids()
                        .is_empty()
                );
            }
        }
    }
}

#[test]
fn all_historical_ids_keep_label_and_json_roundtrips() {
    assert_eq!(AlphaRuleId::default_order().len(), 15);
    for id in AlphaRuleId::default_order() {
        assert_eq!(id.label().parse::<AlphaRuleId>().unwrap(), id);
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(serde_json::from_str::<AlphaRuleId>(&json).unwrap(), id);
    }
    assert_eq!(
        serde_json::from_str::<AlphaRuleId>("\"E3rLong\"").unwrap(),
        AlphaRuleId::E3rLong
    );
}

#[test]
fn supported_rules_keep_registration_order_and_parameter_overrides() {
    let mut config = Config::load("config.yaml").unwrap();
    let expected = vec![
        AlphaRuleId::R2sHq,
        AlphaRuleId::S2cShortOiDepthCvd,
        AlphaRuleId::MsrRevLong,
    ];
    config.alpha.live = vec!["R2S-HQ".into(), "S2C-SHORT-OI-DEPTH-CVD".into()];
    assert_eq!(AlphaRegistry::all_from_config(&config).rule_ids(), expected);
    config
        .alpha
        .rules
        .get_mut("R2S-HQ")
        .unwrap()
        .min_liquidity_score = Some(73);
    let candidates =
        AlphaRegistry::from_config(&config).evaluate_candidates(&FeatureSnapshot::default());
    assert_eq!(
        candidates
            .iter()
            .find(|c| c.rule_id == AlphaRuleId::R2sHq)
            .unwrap()
            .min_liquidity_score,
        73
    );
}

#[test]
fn retired_explicit_layer_must_not_activate_legacy_fallback() {
    let mut config = Config::default();
    config.alpha = Default::default();
    config.alpha.enabled = vec!["R2S-HQ".into()];
    config.alpha.research = vec!["E3R-LONG".into()];
    assert!(config.alpha.active_rule_labels().is_empty());
    assert!(config.alpha.research_rule_labels().is_empty());
    assert_eq!(config.alpha.stage_for_label("R2S-HQ"), None);
}
