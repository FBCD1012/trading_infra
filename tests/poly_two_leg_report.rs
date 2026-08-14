use std::{fs, process::Command};

use trading_system::research::poly_two_leg_report::{
    PolyTwoLegParseRejectionReasonV1, PolyTwoLegReportConfig, build_poly_two_leg_report,
    load_poly_two_leg_markouts, write_poly_two_leg_report_compressed,
};

const HEADER: &str = "schema_version,settlement_price_source,settlement_price_protocol,sample_id,event_cluster_id,sample_phase,sample_time,timely,up_win,outcome,up_result_r,poly_path_up_probability,poly_path_ready,binance_raw_up_probability,binance_fair_up_probability,binance_ready,fused_up_probability,fused_ready,poly_backoff_level,fused_backoff_level,markov_model_version,binance_model_version,fusion_model_version,protocol_version,feature_version";

fn row(
    sample_id: &str,
    event_id: &str,
    phase: &str,
    sample_time_ms: i64,
    up_win: bool,
    poly: f64,
    binance: f64,
    fused: f64,
) -> String {
    let result = if up_win { 0.8 } else { -1.0 };
    format!(
        "poly_two_leg_markout.v3,AggTradeLast,first-post-boundary-agg-trade.v1,{sample_id},{event_id},{phase},{sample_time_ms},true,{up_win},WIN,{result},{poly},true,0.537,{binance},true,{fused},true,exact,exact,poly-v1,binance-v1,fusion-v1,poly-two-leg-time-v1,poly-two-leg-context-v3-anchor"
    )
}

#[test]
fn loader_preserves_raw_probability_and_protocol_lineage_for_future_oos() {
    let root = std::env::temp_dir().join(format!(
        "poly-two-leg-report-{}-oos-lineage",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let active = root.join("markouts.csv");
    fs::write(
        &active,
        format!(
            "{HEADER}\n{}\npoly_two_leg_markout.v2,AggTradeLast,first-post-boundary-agg-trade.v1,bad,event-bad,M0,10000,true,true,WIN,0.8,0.7,true,0.537,0.6,true,0.75,true,exact,exact,poly-v1,binance-v1,fusion-v1,poly-two-leg-time-v1,poly-two-leg-context-v3-anchor\n",
            row("strict", "event-new", "M0", 30_000, true, 0.7, 0.6, 0.75)
        ),
    )
    .unwrap();

    let loaded = load_poly_two_leg_markouts(&active).expect("load");
    let _ = fs::remove_dir_all(root);

    assert_eq!(loaded.rows.len(), 1);
    assert_eq!(loaded.rows[0].binance_raw_up_probability, Some(0.537));
    assert_eq!(loaded.rows[0].protocol_version, "poly-two-leg-time-v1");
    assert_eq!(
        loaded.rows[0].feature_version,
        "poly-two-leg-context-v3-anchor"
    );
    assert_eq!(
        loaded
            .rejection_counts
            .get(&PolyTwoLegParseRejectionReasonV1::UnsupportedSchema),
        Some(&1)
    );
}

#[test]
fn report_loader_reads_active_and_compressed_rotated_sources() {
    let root = std::env::temp_dir().join(format!(
        "poly-two-leg-report-{}-archives",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let active = root.join("markouts.csv");
    let archive_raw = root.join("markouts.csv.1");
    fs::write(
        &active,
        format!(
            "{HEADER}\n{}\n",
            row("a", "event-a", "M0", 10_000, true, 0.70, 0.60, 0.75)
        ),
    )
    .unwrap();
    fs::write(
        &archive_raw,
        format!(
            "{HEADER}\n{}\n",
            row("b", "event-b", "M5", 20_000, false, 0.30, 0.40, 0.25)
        ),
    )
    .unwrap();
    assert!(
        Command::new("gzip")
            .arg("-f")
            .arg(&archive_raw)
            .status()
            .unwrap()
            .success()
    );

    let loaded = load_poly_two_leg_markouts(&active).expect("load");

    assert_eq!(loaded.source_files.len(), 2);
    assert_eq!(loaded.rows.len(), 2);
    assert_eq!(loaded.rejected_rows, 0);
}

#[test]
fn report_loader_rejects_legacy_or_non_aggtrade_settlements() {
    let root = std::env::temp_dir().join(format!(
        "poly-two-leg-report-{}-strict-settlement",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let active = root.join("markouts.csv");
    fs::write(
        &active,
        format!(
            "{HEADER}\n\
             poly_two_leg_markout.v2,,,legacy,event-old,M0,10000,true,true,WIN,0.8,0.7,true,0.537,0.6,true,0.75,true,exact,exact,poly-v1,binance-v1,fusion-v1,poly-two-leg-time-v1,poly-two-leg-context-v3-anchor\n\
             poly_two_leg_markout.v3,SnapshotLast,first-post-boundary-agg-trade.v1,bad-source,event-bad,M0,20000,true,true,WIN,0.8,0.7,true,0.537,0.6,true,0.75,true,exact,exact,poly-v1,binance-v1,fusion-v1,poly-two-leg-time-v1,poly-two-leg-context-v3-anchor\n\
             {}\n",
            row("strict", "event-new", "M0", 30_000, true, 0.7, 0.6, 0.75)
        ),
    )
    .unwrap();

    let loaded = load_poly_two_leg_markouts(&active).expect("load");
    let _ = fs::remove_dir_all(root);

    assert_eq!(loaded.input_rows, 3);
    assert_eq!(loaded.rows.len(), 1);
    assert_eq!(loaded.rows[0].sample_id, "strict");
    assert_eq!(loaded.rejected_rows, 2);
}

#[test]
fn report_computes_channel_quality_edge_and_backoff_usage() {
    let rows = vec![
        trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
            "event-a", "M0", 10_000, true, 0.70, 0.60, 0.75,
        ),
        trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
            "event-b", "M5", 20_000, false, 0.30, 0.40, 0.25,
        ),
    ];
    let report = build_poly_two_leg_report(
        &rows,
        &[],
        PolyTwoLegReportConfig {
            train_fraction: 0.0,
            bootstrap_iterations: 200,
            ..Default::default()
        },
    )
    .expect("report");

    assert_eq!(report.independent_events, 2);
    assert_eq!(report.poly_metrics.samples, 2);
    assert_eq!(report.binance_metrics.samples, 2);
    assert_eq!(report.fused_metrics.samples, 2);
    assert!(report.fused_metrics.brier.unwrap() < report.binance_metrics.brier.unwrap());
    assert!(report.condition_ev_r.unwrap() > 0.0);
    assert!(report.edge_vs_baseline_r.unwrap() >= 0.0);
    assert_eq!(report.backoff_usage.get("poly:exact"), Some(&2));
    assert_eq!(report.backoff_usage.get("fusion:exact"), Some(&2));
}

#[test]
fn report_writer_always_emits_compressed_json() {
    let root =
        std::env::temp_dir().join(format!("poly-two-leg-report-{}-output", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let report = build_poly_two_leg_report(
        &[
            trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
                "event-a", "M0", 10_000, true, 0.70, 0.60, 0.75,
            ),
        ],
        &[],
        PolyTwoLegReportConfig {
            train_fraction: 0.0,
            bootstrap_iterations: 50,
            ..Default::default()
        },
    )
    .unwrap();
    let output =
        write_poly_two_leg_report_compressed(&report, &root.join("report.json"), &root, 10_000_000)
            .expect("write");

    assert_eq!(
        output.extension().and_then(|value| value.to_str()),
        Some("gz")
    );
    assert!(output.exists());
    assert!(!root.join("report.json").exists());
}

#[test]
fn report_produces_out_of_sample_base_rate_logistic_and_ev_intervals() {
    let rows = (0..20)
        .flat_map(|event_index| {
            let event_start_ms = event_index * 600_000;
            let up_win = event_index % 2 == 0;
            [("M0", 0), ("M3", 180_000), ("M5", 300_000), ("M8", 480_000)]
                .into_iter()
                .map(move |(phase, offset)| {
                    let mut row = trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
                        &format!("event-{event_index}"),
                        phase,
                        event_start_ms + offset,
                        up_win,
                        if up_win { 0.65 } else { 0.35 },
                        if up_win { 0.60 } else { 0.40 },
                        if up_win { 0.70 } else { 0.30 },
                    );
                    row.target_markout_ms = event_start_ms + 600_000;
                    row
                })
        })
        .collect::<Vec<_>>();
    let report = build_poly_two_leg_report(
        &rows,
        &[],
        PolyTwoLegReportConfig {
            train_fraction: 0.50,
            bootstrap_iterations: 200,
            ..Default::default()
        },
    )
    .unwrap();

    assert!(report.base_rate_metrics.samples > 0);
    assert!(report.logistic_metrics.samples > 0);
    assert!(report.condition_ev_ci_lower_r.is_some());
    assert!(report.condition_ev_ci_upper_r.is_some());
}

#[test]
fn flat_outcome_is_a_loss_for_both_up_and_down_guidance() {
    let mut row =
        trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
            "flat-event",
            "M5",
            10_000,
            false,
            0.30,
            0.30,
            0.20,
        );
    row.outcome = "FLAT".to_string();
    row.up_result_r = -1.0;
    let report = build_poly_two_leg_report(
        &[row],
        &[],
        PolyTwoLegReportConfig {
            train_fraction: 0.0,
            bootstrap_iterations: 50,
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(report.condition_ev_r, Some(-1.0));
}

#[test]
fn report_drops_entire_boundary_event_until_training_settlement_is_prior() {
    let mut training =
        trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
            "train", "M0", 0, true, 0.60, 0.60, 0.70,
        );
    training.target_markout_ms = 1_000;
    let boundary_m0 =
        trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
            "boundary", "M0", 1_000, true, 0.60, 0.60, 0.70,
        );
    let boundary_m3 =
        trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
            "boundary", "M3", 1_300, true, 0.60, 0.60, 0.70,
        );
    let future =
        trading_system::research::poly_two_leg_report::PolyTwoLegReportRow::from_complete_event(
            "future", "M0", 2_000, true, 0.60, 0.60, 0.70,
        );
    let report = build_poly_two_leg_report(
        &[training, boundary_m0, boundary_m3, future],
        &[],
        PolyTwoLegReportConfig {
            train_fraction: 0.0,
            training_event_count: Some(1),
            bootstrap_iterations: 50,
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(report.independent_events, 1);
    assert_eq!(report.validation_from_ms, Some(2_000));
}
