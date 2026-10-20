use chrono::{TimeZone, Utc};
use trading_core::market_ingress::{MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1};
use trading_infra::market_tape::{
    CommittedMarketRawFrame, MarketRawRecordKindV1, RawMarketPayload,
};
use trading_research::joint_microstructure_rebuild::candidate_v3::{JointInput, project};
use trading_research::v3_joint_dataset::TradeReplay;

fn trade(
    seq: u64,
    id: u64,
    t: i64,
    received: i64,
    generation: u64,
    maker: bool,
) -> CommittedMarketRawFrame {
    CommittedMarketRawFrame {kind:MarketRawRecordKindV1::Data,feed:MarketFeedKind::AggTrade,symbol:"BTCUSDT".into(),connection_generation:generation,
        identity:Some(MarketFrameIdentityV1::new(MarketFeedKind::AggTrade,"BTCUSDT",seq,generation,Utc.timestamp_millis_opt(received).unwrap()).unwrap()),
        durable_at:Utc.timestamp_millis_opt(received).unwrap(),source:Some(MarketFrameSourceV1::WebSocket),
        payload:RawMarketPayload::Text(serde_json::to_vec(&serde_json::json!({"e":"aggTrade","s":"BTCUSDT","a":id,"T":t,"p":"100.0","q":"2.0","m":maker})).unwrap()),payload_sha256:"fixture".into(),reason:None}
}
fn base() -> JointInput {
    JointInput {
        window_start_ms: 1_200_000,
        target_ms: 1_800_000,
        original_probability: 0.6123456789,
        p2: 0.6,
        p3: 0.65,
        path_phase120: [1.; 6],
        path: [1.; 9],
    }
}

fn phase(seconds: i64) -> trading_research::wall_candidate_replay::CandidatePhaseEvidence {
    use trading_core::{liquidity_candidates_v3::*, liquidity_domain::LiquiditySide};
    let policy = CandidatePolicyV3::default();
    let bid = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        100.,
        1_000_000.,
        &[CandidateLevelV3 {
            price: 99.99,
            quantity: 2000.,
            peer_median_notional: Some(10_000.),
        }],
        &policy,
    )
    .unwrap();
    trading_research::wall_candidate_replay::CandidatePhaseEvidence {
        cutoff_ms: 1_200_000 + seconds * 1000,
        observed_at_ms: 1_200_000 + seconds * 1000 - 20,
        tape_metadata_at_ms: 1_200_000 + seconds * 1000 - 10,
        prerequisite_receipt_bound_ms: 1_200_000 + seconds * 1000 - 10,
        ingress_sequence: seconds as u64,
        connection_generation: 1,
        snapshot_ingress_sequence: 1,
        depth_update_id: seconds as u64,
        mid_price: 100.,
        bid_observed_extent_bps: 50.,
        ask_observed_extent_bps: 50.,
        candidates: LiquidityCandidateEvidenceV3 {
            schema_version: "liquidity_candidate_evidence.v3".into(),
            policy_version: CANDIDATE_POLICY_V3.into(),
            policy,
            peer_statistics: CandidatePeerStatisticsV3 {
                method: "nearest_price_excluding_self_linear_median.v1".into(),
                local_peer_levels: 50,
                minimum_peer_levels: 20,
            },
            bid: Some(bid),
            ask: Some(LiquidityCandidatesSideV3::default()),
            rejections: vec![],
        },
    }
}

fn live_phase(
    seconds: i64,
) -> trading_research::joint_microstructure_rebuild::candidate_v3::LiveCandidatePhase {
    use trading_core::liquidity_wall_v2::{NearBookEvidenceV1, NearBookSideV1};
    let p = phase(seconds);
    trading_research::joint_microstructure_rebuild::candidate_v3::LiveCandidatePhase {
        cutoff_ms: p.cutoff_ms,
        generated_at_ms: p.tape_metadata_at_ms,
        received_at_ms: p.prerequisite_receipt_bound_ms,
        source_run_id: "run".into(),
        source_config_hash: "config".into(),
        evidence: NearBookEvidenceV1 {
            schema_version: "near_book_evidence.v1".into(),
            observed_at_ms: p.observed_at_ms,
            depth_update_id: p.depth_update_id,
            reference_mid_price: p.mid_price,
            candidate_admission: Some(p.candidates),
            bid: NearBookSideV1 {
                observed_extent_bps: p.bid_observed_extent_bps,
                bands: vec![],
                largest_levels: vec![],
            },
            ask: NearBookSideV1 {
                observed_extent_bps: p.ask_observed_extent_bps,
                bands: vec![],
                largest_levels: vec![],
            },
        },
    }
}

#[test]
fn live_v3_projection_matches_historical_arithmetic_without_inventing_tape_ids() {
    use trading_research::joint_microstructure_rebuild::candidate_v3::{
        feature_names, project_live,
    };
    let historical = project(&base(), Some([&phase(120), &phase(180)]))
        .unwrap()
        .unwrap();
    let live = project_live(&base(), Some([&live_phase(120), &live_phase(180)]))
        .unwrap()
        .unwrap();
    assert_eq!(live.names, feature_names().unwrap());
    assert_eq!(live.names, historical.names);
    assert!(
        live.values
            .iter()
            .zip(historical.values)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
    assert!(
        !serde_json::to_string(&live_phase(120))
            .unwrap()
            .contains("ingress_sequence")
    );
}

#[test]
fn live_v3_rejects_late_receipt_stale_source_switch_and_wrong_policy() {
    use trading_research::joint_microstructure_rebuild::candidate_v3::project_live;
    for mutation in 0..6 {
        let a = live_phase(120);
        let mut b = live_phase(180);
        match mutation {
            0 => b.received_at_ms = b.cutoff_ms + 1,
            1 => b.evidence.observed_at_ms = b.cutoff_ms - 2001,
            2 => b.source_run_id = "restart".into(),
            3 => b.source_config_hash = "changed".into(),
            4 => {
                b.evidence
                    .candidate_admission
                    .as_mut()
                    .unwrap()
                    .policy
                    .minimum_absolute_notional_usdt = 1.
            }
            _ => b.generated_at_ms = b.received_at_ms + 1,
        }
        assert!(
            project_live(&base(), Some([&a, &b])).is_err(),
            "mutation {mutation}"
        );
    }
    assert!(project_live(&base(), None).unwrap().is_none());
    let a = live_phase(120);
    let mut b = live_phase(180);
    b.evidence.candidate_admission.as_mut().unwrap().bid = Some(Default::default());
    assert!(project_live(&base(), Some([&a, &b])).unwrap().is_none());
}

#[test]
fn frozen_v3_loader_validates_manifest_clocks_names_and_exact_fallback() {
    use serde_json::json;
    use trading_research::joint_microstructure_rebuild::{
        candidate_v3::{Enhancement, FEATURE_PROTOCOL},
        frozen_v3::FrozenV3,
        model::Model,
    };
    use trading_research::raw_joint_model::sha;
    let root = std::env::temp_dir().join(format!(
        "v3-oos-loader-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("wall_candidate.json");
    let features = project(&base(), Some([&phase(120), &phase(180)]))
        .unwrap()
        .unwrap();
    let model = Model::fit(&vec![features.values.clone(); 40], &vec![0; 40], 1, 20, 10).unwrap();
    let enhancement = Enhancement::new(features.names.clone(), model, 0.5).unwrap();
    let artifact = json!({"schema_version":"joint_v3_probability_enhancement.v1","feature_protocol":FEATURE_PROTOCOL,
        "frozen_base_sha256":"a".repeat(64),"dataset_sha256":"b".repeat(64),"variant":"wall",
        "selection":{"trained_through_ms":600000,"selected_through_ms":700000,"calibrated_through_ms":800000,"feature_count":156,"weight":0.5},
        "enhancement":enhancement,"frozen_at_ms":900000,"actionable":false,"release_ready":false,"requires_prospective_validation":true});
    let save = |v: &serde_json::Value| {
        std::fs::write(&path, serde_json::to_vec(v).unwrap()).unwrap();
        std::fs::write(root.join("report.json"),serde_json::to_vec(&json!({"frozen_base_sha256":v["frozen_base_sha256"],"dataset_sha256":v["dataset_sha256"],
            "artifact_sha256":{"wall_candidate.json":sha(&path).unwrap()}})).unwrap()).unwrap();
    };
    save(&artifact);
    let candidate = FrozenV3::load(&path).unwrap();
    let predict = |start, decision, input| {
        candidate.predict(
            start,
            decision,
            base().original_probability,
            &"a".repeat(64),
            input,
        )
    };
    let fallback = predict(1200000, 1381000, None).unwrap();
    assert_eq!(
        fallback["final"][0].as_f64().unwrap().to_bits(),
        base().original_probability.to_bits()
    );
    let final_p = predict(1200000, 1381000, Some(&features)).unwrap();
    assert_eq!(final_p["route"], "V3_WALL_ENHANCEMENT");
    assert_eq!(
        final_p["final"][0].as_f64().unwrap().to_bits(),
        enhancement
            .predict(base().original_probability, Some(&features))
            .unwrap()
            .to_bits()
    );
    assert!(predict(600000, 781000, Some(&features)).is_err());
    assert!(predict(1200000, 1382001, Some(&features)).is_err());
    for mutation in 0..5 {
        let mut bad = artifact.clone();
        match mutation {
            0 => bad["frozen_at_ms"] = json!(750000),
            1 => bad["enhancement"]["names"][0] = json!("wrong"),
            2 => bad["feature_protocol"] = json!("wrong"),
            3 => bad["actionable"] = json!(true),
            _ => bad["selection"]["weight"] = json!(0.25),
        }
        save(&bad);
        assert!(FrozenV3::load(&path).is_err(), "mutation {mutation}");
    }
    save(&artifact);
    std::fs::write(&path, b"{}").unwrap();
    assert!(FrozenV3::load(&path).is_err());
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn v3_projection_keeps_sides_lanes_and_truncation_separate() {
    let a = phase(120);
    let mut b = phase(180);
    let x = project(&base(), Some([&a, &b])).unwrap().unwrap();
    assert_eq!(x.names.len(), x.values.len());
    assert!(
        x.names
            .iter()
            .any(|s| s == "phase180_bid_single_retained_log_notional")
    );
    assert!(
        !x.names
            .iter()
            .any(|s| s.contains("cancel") || s.contains("execution"))
    );
    b.candidates.bid.as_mut().unwrap().total_single_levels = 2;
    assert!(project(&base(), Some([&a, &b])).is_err());
    b.candidates.bid.as_mut().unwrap().single_levels_truncated = true;
    assert!(project(&base(), Some([&a, &b])).unwrap().is_some());
}
#[test]
fn projection_rejects_wrong_policy_future_stale_missing_side() {
    let a = phase(120);
    for mutate in [0, 1, 2, 3] {
        let mut b = phase(180);
        match mutate {
            0 => b.candidates.policy.minimum_absolute_notional_usdt = 1.,
            1 => b.prerequisite_receipt_bound_ms = b.cutoff_ms + 1,
            2 => b.observed_at_ms = b.cutoff_ms - 2001,
            _ => b.candidates.ask = None,
        };
        assert!(project(&base(), Some([&a, &b])).is_err());
    }
}
#[test]
fn no_current_candidates_means_fallback_even_if_m2_had_wall() {
    let a = phase(120);
    let mut b = phase(180);
    b.candidates.bid = Some(Default::default());
    assert!(project(&base(), Some([&a, &b])).unwrap().is_none());
}

#[test]
fn observed_extent_is_distinguished_from_sparse_candidates() {
    let a = phase(120);
    let mut b = phase(180);
    let before = project(&base(), Some([&a, &b])).unwrap().unwrap();
    b.bid_observed_extent_bps = 0.5;
    let after = project(&base(), Some([&a, &b])).unwrap().unwrap();
    assert_ne!(before.values, after.values);
    b.ask_observed_extent_bps = f64::NAN;
    assert!(project(&base(), Some([&a, &b])).is_err());
}

#[test]
fn missing_wall_does_not_synthesize_zero_features() {
    assert!(project(&base(), None).unwrap().is_none());
}

#[test]
fn tree_enhancement_has_exact_fallback_and_rejects_incompatible_features() {
    use trading_research::joint_microstructure_rebuild::{
        candidate_v3::{Enhancement, FEATURE_PROTOCOL},
        model::Model,
    };
    let a = phase(120);
    let b = phase(180);
    let features = project(&base(), Some([&a, &b])).unwrap().unwrap();
    let m = Model::fit(&vec![features.values.clone(); 40], &vec![0; 40], 1, 20, 10).unwrap();
    let model = Enhancement::new(features.names.clone(), m, 0.5).unwrap();
    let original = base().original_probability;
    assert_eq!(
        model.predict(original, None).unwrap().to_bits(),
        original.to_bits()
    );
    assert!(model.predict(original, Some(&features)).unwrap() > original);
    let restored = Enhancement::from_value(serde_json::to_value(&model).unwrap()).unwrap();
    assert_eq!(
        model.predict(original, Some(&features)).unwrap(),
        restored.predict(original, Some(&features)).unwrap()
    );
    let mut bad = features.clone();
    bad.protocol = format!("{FEATURE_PROTOCOL}-wrong");
    assert!(model.predict(original, Some(&bad)).is_err());
    bad = features.clone();
    bad.names.swap(0, 1);
    assert!(model.predict(original, Some(&bad)).is_err());
    let mut bad = serde_json::to_value(&model).unwrap();
    bad["model"]["trees"][0] = serde_json::json!({"Split":{"feature":100000,"threshold":0.,"left":{"Leaf":[0.,0.,0.]},"right":{"Leaf":[0.,0.,0.]}}});
    assert!(Enhancement::from_value(bad).is_err());
}
#[test]
fn malformed_base_rejected_even_without_wall() {
    let mut b = base();
    b.p2 = f64::NAN;
    assert!(project(&b, None).is_err());
}
#[test]
fn all_trade_windows_enumerated_without_old_wall_observations() {
    let mut r = TradeReplay::default();
    r.accept(trade(1, 1, 600_000, 600_010, 1, false)).unwrap();
    r.accept(trade(2, 2, 2_400_100, 2_400_110, 1, false))
        .unwrap();
    assert_eq!(r.window_starts(), vec![600_000, 1_200_000, 1_800_000]);
}
#[test]
fn sequence_gap_and_generation_gap_invalidate_overlapping_windows() {
    for second in [
        trade(3, 2, 120_100, 120_110, 1, false),
        trade(2, 3, 120_100, 120_110, 1, false),
        trade(2, 2, 120_100, 120_110, 2, false),
    ] {
        let mut r = TradeReplay::default();
        r.accept(trade(1, 1, 119_900, 119_910, 1, false)).unwrap();
        r.accept(second).unwrap();
        assert!(!r.continuous(119_900, 120_100));
    }
}
#[test]
fn duplicated_trade_identity_includes_aggressor_side() {
    let mut r = TradeReplay::default();
    r.accept(trade(1, 1, 120_000, 120_010, 1, false)).unwrap();
    r.accept(trade(2, 1, 120_000, 120_020, 1, false)).unwrap();
    assert_eq!(r.duplicates, 1);
    r.accept(trade(3, 1, 120_000, 120_030, 1, true)).unwrap();
    assert!(!r.continuous(119_000, 121_000));
}

#[test]
fn proven_nonadjacent_replay_duplicate_does_not_create_fake_gap() {
    for missing_local in [false, true] {
        let mut r = TradeReplay::default();
        r.accept(trade(1, 1, 119_900, 119_910, 1, false)).unwrap();
        r.accept(trade(2, 2, 120_100, 120_110, 1, true)).unwrap();
        r.accept(trade(
            if missing_local { 4 } else { 3 },
            1,
            119_900,
            120_200,
            1,
            false,
        ))
        .unwrap();
        assert_eq!(r.duplicates, 1);
        assert_eq!(r.historical_duplicates, 1);
        assert_eq!(r.continuous(119_900, 120_200), !missing_local);
        assert_eq!(r.price_at(121_000, 122_000, 2000).unwrap().1, 120_100);
        assert!(r.price_at(124_000, 125_000, 2000).is_err());
    }
}
#[test]
fn replay_duplicates_do_not_hide_generation_or_underlying_identity_conflicts() {
    let mut r = TradeReplay::default();
    r.accept(trade(1, 1, 120_000, 120_010, 1, false)).unwrap();
    r.accept(trade(2, 1, 120_000, 120_020, 2, false)).unwrap();
    assert_eq!(r.duplicates, 1);
    assert!(!r.continuous(120_000, 120_020));
    let mut r = TradeReplay::default();
    for (seq, last) in [(1, 11), (2, 11), (3, 12)] {
        let mut f = trade(seq, 1, 120_000, 120_000 + seq as i64, 1, false);
        if let RawMarketPayload::Text(b) = &mut f.payload {
            let mut v: serde_json::Value = serde_json::from_slice(b).unwrap();
            v["f"] = serde_json::json!(10);
            v["l"] = serde_json::json!(last);
            *b = serde_json::to_vec(&v).unwrap();
        }
        r.accept(f).unwrap();
    }
    assert_eq!(r.records, 1);
    assert_eq!(r.duplicates, 1);
    assert_eq!(r.rejected_order, 1);
    assert!(!r.continuous(120_000, 120_010));
}
#[test]
fn last_before_strike_and_first_after_settlement_are_distinct() {
    let mut r = TradeReplay::default();
    r.accept(trade(1, 1, 599_900, 599_910, 1, false)).unwrap();
    r.accept(trade(2, 2, 600_100, 600_110, 1, false)).unwrap();
    assert_eq!(r.price_at(600_000, 602_000, 2000).unwrap().1, 599_900);
    assert_eq!(r.settlement_at(600_000).unwrap().1, 600_100);
    assert!(r.price_at(600_000, 599_905, 2000).is_err());
}
#[test]
fn cannot_use_future_bucket_or_late_second() {
    let mut r = TradeReplay::default();
    r.accept(trade(1, 1, 119_999, 123_100, 1, false)).unwrap();
    assert!(r.price_at(120_000, 122_000, 3000).is_err());
    assert!(r.price_at(119_000, 130_000, 3000).is_err());
}

fn frozen() -> trading_research::fixed_joint_oos::FrozenJoint {
    use trading_core::raw_joint_probability::{LogisticModel, fusion_feature_names};
    use trading_research::{
        fixed_joint_model::{FrozenPath, PathHead},
        fixed_joint_oos::FrozenJoint,
        ten_minute_m2::{
            FrozenM2ProbabilityModel, M2_MODEL_SCHEMA_VERSION, M2Candidate, M2ModelState,
            candidate_feature_names,
        },
    };
    let direction = |candidate: M2Candidate| FrozenM2ProbabilityModel {
        schema_version: M2_MODEL_SCHEMA_VERSION.into(),
        model_version: candidate.name().into(),
        protocol_hash: "test".into(),
        candidate,
        trained_through_ms: 1,
        feature_names: candidate_feature_names(candidate)
            .iter()
            .map(|s| s.to_string())
            .collect(),
        feature_means: vec![0.],
        feature_scales: vec![1.],
        coefficients: vec![0., 0.1],
        l2_penalty: 1.,
        training_summary: Default::default(),
        state: M2ModelState::CollectingOos,
        blockers: vec![],
        actionable: false,
    };
    let model = |names: Vec<String>| {
        let n = names.len();
        LogisticModel {
            feature_names: names,
            means: vec![0.; n],
            scales: vec![1.; n],
            coefficients: vec![0.01; n + 1],
            l2: 1.,
            actionable: false,
        }
    };
    FrozenJoint {
        schema_version: "fixed_direction_path_joint.v1".into(),
        variant_order: vec![
            "no_path".into(),
            "additive_path".into(),
            "interactive_path".into(),
        ],
        models: vec![
            model(vec!["logit_m2".into(), "logit_m3".into()]),
            model(fusion_feature_names(false)),
            model(fusion_feature_names(true)),
        ],
        m2: direction(M2Candidate::M2ZOnly),
        m3: direction(M2Candidate::M3DistanceShadow),
        path: FrozenPath {
            schema_version: "raw_path_quantile_model.v1".into(),
            feature_names: trading_core::raw_path_features::FEATURE_NAMES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            quantiles: [0.5, 0.8, 0.95],
            trained_through_ms: 1,
            selected_through_ms: 1,
            heads: [120, 180]
                .into_iter()
                .flat_map(|phase| {
                    ["up", "down"].into_iter().map(move |s| PathHead {
                        phase,
                        side: s.into(),
                        constants: [1., 2., 3.],
                        models: vec![],
                    })
                })
                .collect(),
            actionable: false,
        },
        fusion_trained_through_ms: 2,
        calibrated_through_ms: 3,
        actionable: false,
        release_ready: false,
    }
}

fn archive(closed: &std::path::Path, frames: &[CommittedMarketRawFrame]) {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    std::fs::create_dir_all(closed).unwrap();
    let mut raw = vec![];
    for f in frames {
        let payload = match &f.payload {
            RawMarketPayload::Text(b) | RawMarketPayload::Binary(b) => b.as_slice(),
            _ => &[],
        };
        let m=serde_json::to_vec(&serde_json::json!({"schema_version":"market_raw_frame.v1","kind":f.kind,"feed":f.feed,"symbol":f.symbol,"ingress_sequence":f.identity.as_ref().map(|i|i.ingress_sequence),"connection_generation":f.connection_generation,"received_at":f.identity.as_ref().map(|i|i.received_at),"durable_at":f.durable_at,"source":f.source,"payload_kind":"text","payload_len":payload.len(),"payload_sha256":format!("{:x}",Sha256::digest(payload)),"reason":null,"service":"test","session_id":"test","run_id":"test"})).unwrap();
        let mut h = Sha256::new();
        h.update(&m);
        h.update(payload);
        raw.extend_from_slice(b"MKTAPE01");
        raw.extend_from_slice(&(m.len() as u32).to_be_bytes());
        raw.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        raw.extend_from_slice(&h.finalize());
        raw.extend(m);
        raw.extend(payload);
    }
    let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    e.write_all(&raw).unwrap();
    let gzip = e.finish().unwrap();
    let sequence = frames
        .last()
        .unwrap()
        .identity
        .as_ref()
        .unwrap()
        .ingress_sequence;
    let stem = format!("segment-000001-19700101T003001.110Z-{sequence:020}");
    std::fs::write(closed.join(format!("{stem}.market-tape-v1.gz")), &gzip).unwrap();
    std::fs::write(closed.join(format!("{stem}.manifest.json")),serde_json::to_vec(&serde_json::json!({"schema_version":"market_tape_segment_manifest.v1","feed":"agg_trade","symbol":"BTCUSDT","raw_bytes":raw.len(),"raw_sha256":format!("{:x}",Sha256::digest(&raw)),"gzip_bytes":gzip.len(),"gzip_sha256":format!("{:x}",Sha256::digest(&gzip)),"closed_at":frames.last().unwrap().durable_at,"last_sequence":sequence,"last_generation":1,"last_data_generation":1,"last_received_at_ms":frames.last().unwrap().durable_at.timestamp_millis(),"segment_epoch":1})).unwrap()).unwrap();
}
#[test]
fn archive_dataset_retains_base_without_wall_and_is_immutable() {
    use trading_research::{raw_joint_model::sha, v3_joint_dataset::build};
    let root = std::env::temp_dir().join(format!(
        "v3-dataset-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let closed = root.join("closed");
    let wall = root.join("wall");
    std::fs::create_dir_all(&wall).unwrap();
    std::fs::write(wall.join("phases.jsonl"), b"").unwrap();
    std::fs::write(wall.join("sources.json"), b"[]").unwrap();
    std::fs::write(wall.join("report.json"),serde_json::to_vec(&serde_json::json!({"schema_version":trading_research::wall_candidate_replay::REPLAY_PROTOCOL,"status":"COMPLETE_RECONSTRUCTION_ONLY","phases_sha256":sha(&wall.join("phases.jsonl")).unwrap(),"sources_sha256":sha(&wall.join("sources.json")).unwrap()})).unwrap()).unwrap();
    let frames = (0..=1201)
        .map(|n| {
            trade(
                n + 1,
                n + 1,
                600_100 + n as i64 * 1000,
                600_110 + n as i64 * 1000,
                1,
                false,
            )
        })
        .collect::<Vec<_>>();
    archive(&closed, &frames);
    let base = root.join("frozen.json");
    std::fs::write(&base, serde_json::to_vec(&frozen()).unwrap()).unwrap();
    let output = root.join("out");
    build(&closed, &wall, &base, &output).unwrap();
    let rows: Vec<trading_research::v3_joint_dataset::JointRow> =
        serde_json::from_slice(&std::fs::read(output.join("dataset.json")).unwrap()).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].wall.is_none());
    assert_eq!(rows[0].wall_reason.as_deref(), Some("MISSING_PHASE"));
    assert!(build(&closed, &wall, &base, &output).is_err());
    std::fs::write(wall.join("phases.jsonl"), b"corrupt").unwrap();
    let bad = root.join("bad");
    assert!(build(&closed, &wall, &base, &bad).is_err());
    assert!(!bad.join("report.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn inference_preserves_original_joint_and_future_outcome_cannot_change_it() {
    let f = frozen();
    f.validate().unwrap();
    let mut predictions = vec![];
    for terminal in [90., 110.] {
        let mut r = TradeReplay::default();
        for n in 0..=1201 {
            let t = 600_100 + n * 1000;
            let mut frame = trade(n as u64 + 1, n as u64 + 1, t, t + 10, 1, n % 2 == 0);
            if t >= 1_800_000 {
                frame.payload=RawMarketPayload::Text(serde_json::to_vec(&serde_json::json!({"e":"aggTrade","s":"BTCUSDT","a":n+1,"T":t,"p":terminal.to_string(),"q":"2","m":n%2==0})).unwrap());
            }
            r.accept(frame).unwrap();
        }
        let row = r.infer_window(1_200_000, &f, &"a".repeat(64)).unwrap();
        let components = trading_research::v3_joint_dataset::JointInference {
            m2: &f.m2,
            m3: &f.m3,
            path: &f.path,
            joint: &f.models[2],
            cutoff_ms: f.cutoff(),
        };
        let same = r
            .infer_components(1_200_000, &components, &"a".repeat(64))
            .unwrap();
        assert_eq!(
            serde_json::to_value(&row).unwrap(),
            serde_json::to_value(same).unwrap()
        );
        let x = trading_core::raw_joint_probability::fusion_features(
            row.input.p2,
            row.input.p3,
            &row.input.path,
            true,
        )
        .unwrap();
        assert_eq!(
            row.input.original_probability.to_bits(),
            f.models[2].predict(&x).unwrap().to_bits()
        );
        // Live OOS settles last-at/before target, not the next trade.
        assert_eq!(row.outcome, 2);
        predictions.push(row.input.original_probability.to_bits());
        let mut future = frozen();
        future.calibrated_through_ms = 1_200_000;
        assert!(r.infer_window(1_200_000, &future, &"a".repeat(64)).is_err());
    }
    assert_eq!(predictions[0], predictions[1]);
}

#[test]
fn matching_single_joint_requires_dependency_hashes_and_prior_cutoffs() {
    use trading_research::{observable_depth_dataset::MatchingBase, raw_joint_model::sha};
    let root = std::env::temp_dir().join(format!(
        "observable-base-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir(&root).unwrap();
    let f = frozen();
    std::fs::write(
        root.join("bases.json"),
        serde_json::to_vec(&serde_json::json!({"m2":f.m2,"m3":f.m3,"path":f.path})).unwrap(),
    )
    .unwrap();
    std::fs::write(
        root.join("joint.json"),
        serde_json::to_vec(
            &serde_json::json!({"actionable":false,"model":f.models[2],"selected_through_ms":3}),
        )
        .unwrap(),
    )
    .unwrap();
    std::fs::write(root.join("report.json"),serde_json::to_vec(&serde_json::json!({"hashes":{"bases":sha(&root.join("bases.json")).unwrap(),"joint":sha(&root.join("joint.json")).unwrap()}})).unwrap()).unwrap();
    let m = MatchingBase::load(&root).unwrap();
    let copied = root.join("copied");
    std::fs::create_dir(&copied).unwrap();
    m.save_exact(&root, &copied).unwrap();
    assert_eq!(
        sha(&root.join("bases.json")).unwrap(),
        sha(&copied.join("bases.json")).unwrap()
    );
    assert_eq!(
        sha(&root.join("joint.json")).unwrap(),
        sha(&copied.join("joint.json")).unwrap()
    );
    assert!(m.save_exact(&root, &copied).is_err());
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("bases.json")).unwrap()).unwrap();
    for case in 0..3 {
        let mut wrong = original.clone();
        match case {
            0 => {
                wrong["m2"] = original["m3"].clone();
                wrong["m3"] = original["m2"].clone();
            }
            1 => wrong["m3"]["protocol_hash"] = serde_json::json!("b".repeat(64)),
            _ => wrong["m2"]["trained_through_ms"] = serde_json::json!(0),
        }
        std::fs::write(root.join("bases.json"), serde_json::to_vec(&wrong).unwrap()).unwrap();
        std::fs::write(root.join("report.json"),serde_json::to_vec(&serde_json::json!({"hashes":{"bases":sha(&root.join("bases.json")).unwrap(),"joint":sha(&root.join("joint.json")).unwrap()}})).unwrap()).unwrap();
        assert!(MatchingBase::load(&root).is_err(), "case {case}");
    }
    assert_eq!(m.inference().cutoff_ms, 3);
    assert_eq!(
        serde_json::to_value(m.inference().joint).unwrap(),
        serde_json::to_value(&f.models[2]).unwrap()
    );
    std::fs::write(root.join("joint.json"), b"{}").unwrap();
    assert!(MatchingBase::load(&root).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_minute_close_is_not_a_complete_m0_history() {
    let mut r = TradeReplay::default();
    let mut seq = 0;
    for n in 0..=1201 {
        let t = 600_100 + n * 1000;
        // One minute has a 30-second silent tail, but all minute keys exist.
        if (870_000..900_000).contains(&t) {
            continue;
        }
        seq += 1;
        r.accept(trade(seq, seq, t, t + 10, 1, false)).unwrap();
    }
    assert_eq!(
        r.infer_window(1_200_000, &frozen(), &"a".repeat(64))
            .unwrap_err()
            .to_string(),
        "M0_MINUTE_CLOSE_STALE"
    );
}

#[test]
fn held_out_labels_cannot_change_selected_tree_or_calibration() {
    use trading_research::{
        joint_microstructure_rebuild::splits::chronological, v3_joint_dataset::JointRow,
        v3_joint_training::evaluate,
    };
    let mut rows = (0..400)
        .map(|i| {
            let mut input = base();
            let offset = i * 600_000;
            input.window_start_ms += offset;
            input.target_ms += offset;
            let mut a = phase(120);
            let mut b = phase(180);
            for p in [&mut a, &mut b] {
                p.cutoff_ms += offset;
                p.observed_at_ms += offset;
                p.tape_metadata_at_ms += offset;
                p.prerequisite_receipt_bound_ms += offset;
            }
            JointRow {
                wall: project(&input, Some([&a, &b])).unwrap(),
                input,
                strike: 100.,
                terminal_price: if i % 2 == 0 { 101. } else { 99. },
                outcome: (i % 2) as usize,
                strike_trade_ms: 1_199_999 + offset,
                settlement_trade_ms: 1_799_999 + offset,
                first_after_boundary_price: None,
                phase_max_received_at_ms: [1_320_000 + offset, 1_380_000 + offset],
                pre_t0_history_available_at_ms: 1_199_999 + offset,
                trade_features: [vec![0.; 27], vec![0.; 27]],
                wall_reason: None,
                wall_ingress: Some([120, 180]),
            }
        })
        .collect::<Vec<_>>();
    let split = chronological(
        &rows
            .iter()
            .map(|r| r.input.window_start_ms)
            .collect::<Vec<_>>(),
        &rows.iter().map(|r| r.input.target_ms).collect::<Vec<_>>(),
    )
    .unwrap();
    rows[*split.test.last().unwrap()].wall = None;
    rows[*split.test.last().unwrap()].wall_reason = Some("MISSING_PHASE".into());
    let first = evaluate(&rows, &split).unwrap();
    for &i in &split.test {
        rows[i].outcome = 1 - rows[i].outcome;
        rows[i].terminal_price = if rows[i].outcome == 0 { 101. } else { 99. };
    }
    let second = evaluate(&rows, &split).unwrap();
    assert_eq!(
        serde_json::to_value(&first.models).unwrap(),
        serde_json::to_value(&second.models).unwrap()
    );
    assert_eq!(
        first.predictions.last().unwrap().wall.to_bits(),
        rows.last().unwrap().input.original_probability.to_bits()
    );
    let mut bad = split.clone();
    bad.tuning.push(split.test[0]);
    assert!(evaluate(&rows, &bad).is_err());
    assert_eq!(
        trading_research::v3_joint_training::evaluate_daily(&rows, &split)
            .err()
            .unwrap()
            .to_string(),
        "INSUFFICIENT_MATCHED_TRAIN_DATES"
    );
    // Exercise the serialized training command contract, including source hashes
    // and loading the saved candidate back into the same inference implementation.
    use trading_research::{
        joint_microstructure_rebuild::candidate_v3::Enhancement, raw_joint_model::sha,
        v3_joint_training::train,
    };
    let root = std::env::temp_dir().join(format!(
        "v3-train-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let dataset = root.join("dataset");
    let output = root.join("trained");
    std::fs::create_dir_all(&dataset).unwrap();
    let f = frozen();
    for row in &mut rows {
        row.input.original_probability = f.models[2]
            .predict(
                &trading_core::raw_joint_probability::fusion_features(
                    row.input.p2,
                    row.input.p3,
                    &row.input.path,
                    true,
                )
                .unwrap(),
            )
            .unwrap();
        if let Some(v) = &mut row.wall {
            v.values[0] = row.input.original_probability;
        }
    }
    std::fs::write(
        dataset.join("dataset.json"),
        serde_json::to_vec(&rows).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dataset.join("frozen_base.json"),
        serde_json::to_vec(&f).unwrap(),
    )
    .unwrap();
    std::fs::write(dataset.join("report.json"),serde_json::to_vec(&serde_json::json!({"schema_version":trading_research::v3_joint_dataset::DATASET_PROTOCOL,"status":"COMPLETE_RECONSTRUCTION_ONLY","dataset_sha256":sha(&dataset.join("dataset.json")).unwrap(),"frozen_base_sha256":sha(&dataset.join("frozen_base.json")).unwrap()})).unwrap()).unwrap();
    train(&dataset, &output).unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("report.json")).unwrap()).unwrap();
    assert_eq!(
        report["artifact_sha256"]["wall_candidate.json"],
        sha(&output.join("wall_candidate.json")).unwrap()
    );
    assert_eq!(
        report["artifact_sha256"]["protocol.json"],
        sha(&output.join("protocol.json")).unwrap()
    );
    let artifact: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("wall_candidate.json")).unwrap())
            .unwrap();
    let candidate = Enhancement::from_value(artifact["enhancement"].clone()).unwrap();
    let p: Vec<trading_research::v3_joint_training::Prediction> = serde_json::from_slice(
        &std::fs::read(output.join("chronological_predictions.json")).unwrap(),
    )
    .unwrap();
    for (prediction, &i) in p.iter().zip(&split.test) {
        assert_eq!(
            prediction.wall.to_bits(),
            candidate
                .predict(rows[i].input.original_probability, rows[i].wall.as_ref())
                .unwrap()
                .to_bits()
        );
    }
    assert!(train(&dataset, &output).is_err());
    std::fs::write(dataset.join("dataset.json"), b"[]").unwrap();
    let corrupt = root.join("corrupt");
    assert!(train(&dataset, &corrupt).is_err());
    assert!(!corrupt.exists());
    std::fs::remove_dir_all(root).unwrap();
}
