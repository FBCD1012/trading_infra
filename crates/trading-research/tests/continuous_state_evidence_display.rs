use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use trading_core::microstructure_evidence::{
    ComponentAvailabilityV1, EvidenceClockV1, EvidenceComponentV1, MicrostructureEvidenceV1,
    PriceResponseFactsV1, RegimeContextFactsV1, TradeHorizonFactsV1, TradeImpulseFactsV1,
    WallLifecycleFactsV1,
};
use trading_research::{
    continuous_trade_gate::live::{cli::render_lines, load_persisted_evidence_state},
    microstructure_evidence_live::LiveEvidenceSidecar,
};

fn temp_root(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "continuous-state-evidence-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn clock(as_of_ms: i64) -> EvidenceClockV1 {
    EvidenceClockV1 {
        exchange_event_at_ms: Some(as_of_ms - 100),
        received_at_ms: as_of_ms - 90,
        durable_at_ms: as_of_ms - 80,
        available_at_ms: as_of_ms - 70,
    }
}

fn available<T>(as_of_ms: i64, facts: T) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Available,
        source_identity: "source".into(),
        quality_epoch: 1,
        clock: clock(as_of_ms),
        facts: Some(facts),
    }
}

fn unavailable<T>(as_of_ms: i64, reason: &str) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Unavailable {
            reason: reason.into(),
        },
        source_identity: "source".into(),
        quality_epoch: 1,
        clock: clock(as_of_ms),
        facts: None,
    }
}

fn snapshot(as_of_ms: i64, warmup: bool) -> MicrostructureEvidenceV1 {
    let horizons = [5, 15, 30, 60, 120, 180]
        .into_iter()
        .map(|horizon_seconds| TradeHorizonFactsV1 {
            horizon_seconds,
            trade_count: 10,
            quote_notional: 100_000.0,
            signed_notional_ratio: -0.5,
            displacement_bps: -1.0,
            path_length_bps: 2.0,
            path_efficiency: 0.5,
        })
        .collect();
    let mut evidence = MicrostructureEvidenceV1 {
        protocol: trading_core::microstructure_evidence::PROTOCOL.into(),
        identity_sha256: String::new(),
        symbol: "BTCUSDT".into(),
        as_of_ms,
        trade: available(as_of_ms, TradeImpulseFactsV1 { horizons }),
        response: available(
            as_of_ms,
            PriceResponseFactsV1 {
                short_horizon_seconds: 5,
                medium_horizon_seconds: 30,
                signed_response_short_bps: -1.0,
                signed_response_medium_bps: -1.0,
                efficiency_short: 0.6,
                efficiency_medium: 0.5,
            },
        ),
        depth: unavailable(as_of_ms, "CONTINUOUS_DEPTH_UNAVAILABLE"),
        wall: unavailable::<WallLifecycleFactsV1>(as_of_ms, "WALL_PROCESS_UNAVAILABLE"),
        regime: if warmup {
            unavailable(as_of_ms, "INSUFFICIENT_20M_HISTORY")
        } else {
            available(
                as_of_ms,
                RegimeContextFactsV1 {
                    closed_candle_count: 20,
                    return_5m_bps: -3.0,
                    return_20m_bps: -7.0,
                    realized_volatility_20m_bps: 8.0,
                    path_efficiency_20m: 0.3,
                    direction_change_ratio_20m: 0.4,
                },
            )
        },
    };
    evidence.seal_identity().unwrap();
    evidence
}

fn persist(root: &PathBuf, evidence: &MicrostructureEvidenceV1) {
    let input = root.join("input");
    let output = root.join("sidecar");
    fs::create_dir_all(&input).unwrap();
    fs::write(
        input.join(format!("{}.json", evidence.as_of_ms)),
        serde_json::to_vec(evidence).unwrap(),
    )
    .unwrap();
    let mut sidecar = LiveEvidenceSidecar::open(&input, &output).unwrap();
    sidecar.scan_once(evidence.as_of_ms + 1).unwrap();
}

fn report(canonical: Value) -> Value {
    json!({
        "status":"RUNNING",
        "updated_at_ms":1_200_000,
        "session":{
            "active_opportunity":{
                "window_start_ms":600_000,
                "target_ms":1_800_000,
                "radius_bps":4.6,
                "state":{"route":"CONTINUOUS_STATE_GATE","original":0.584,
                    "expert":0.642,"weight":0.531,"probability":0.61},
                "opportunity":{"selected":true,"direction":"UP","direction_probability":0.61}
            },
            "latest_settlement":null,
            "selected_scored":3,
            "selected_pending":1
        },
        "collection":{"status":"COLLECTING"},
        "canonical_evidence":canonical
    })
}

#[test]
fn cli_renders_four_lines_from_persisted_records_only() {
    let root = temp_root("ready");
    let evidence = snapshot(781_000, false);
    persist(&root, &evidence);
    let canonical = load_persisted_evidence_state(&root.join("sidecar"), 781_000).unwrap();
    let lines = render_lines(&report(canonical));
    let text = lines.join("\n");
    assert_eq!(lines.len(), 4);
    assert!(text.contains("开多 ↑ 61.0%"), "{text}");
    assert!(text.contains("方向压力与价格响应"), "{text}");
    assert!(text.contains(&evidence.identity_sha256[..18]), "{text}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn warmup_reason_is_explicit_and_not_rendered_as_neutral_market_state() {
    let root = temp_root("warmup");
    let evidence = snapshot(781_000, true);
    persist(&root, &evidence);
    let canonical = load_persisted_evidence_state(&root.join("sidecar"), 781_000).unwrap();
    let text = render_lines(&report(canonical)).join("\n");
    assert!(text.contains("20分钟历史不足"), "{text}");
    assert!(!text.contains("中性") && !text.contains("无压力"), "{text}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_sidecar_never_changes_model_probability_or_route() {
    let root = temp_root("missing");
    let canonical = load_persisted_evidence_state(&root.join("missing"), 781_000).unwrap();
    let rendered = render_lines(&report(canonical)).join("\n");
    assert!(rendered.contains("开多 ↑ 61.0%"), "{rendered}");
    assert!(rendered.contains("规范证据未持久化"), "{rendered}");
    assert!(rendered.contains("连续半径增强"), "{rendered}");
}

#[test]
fn cli_does_not_recompute_probability_threshold_or_evidence_label() {
    let root = temp_root("no-recompute");
    // Persisted evidence points down; the frozen model decision points up.
    let evidence = snapshot(781_000, false);
    persist(&root, &evidence);
    let canonical = load_persisted_evidence_state(&root.join("sidecar"), 781_000).unwrap();
    let rendered = render_lines(&report(canonical)).join("\n");
    assert!(rendered.contains("开多 ↑ 61.0%"), "{rendered}");
    assert!(rendered.contains("证据方向 空 ↓"), "{rendered}");
    assert!(!rendered.contains("开空"), "{rendered}");
    fs::remove_dir_all(root).unwrap();
}
