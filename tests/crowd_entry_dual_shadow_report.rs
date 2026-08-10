use std::{fs, process::Command};

use trading_system::research::crowd_entry_dual_shadow::{
    DUAL_SHADOW_HEALTH_SCHEMA_VERSION, build_dual_shadow_health_report,
};

#[test]
fn report_deduplicates_events_scores_only_timely_decisive_rows_and_lists_collection_blockers() {
    let input = fixture_dir("report");
    write_fixture(&input);

    let report = build_dual_shadow_health_report(&input, 1_400_000).unwrap();

    assert_eq!(report.schema_version, DUAL_SHADOW_HEALTH_SCHEMA_VERSION);
    assert_eq!(report.counts.unique_opportunities, 2);
    assert_eq!(report.counts.unique_first_ready_freezes, 4);
    assert_eq!(report.counts.independent_scored_first_ready_events, 1);
    assert_eq!(report.counts.exact_paired_comparisons, 1);
    assert_eq!(report.counts.duplicate_rows, 3);
    assert_eq!(report.counts.late_settlements, 1);
    assert_eq!(report.counts.flat_settlements, 1);
    assert_eq!(report.counts.missing_settlements, 1);
    assert_eq!(report.counts.timestamp_mismatches, 1);
    assert_eq!(report.coverage.session_counts.get("asia"), Some(&2));
    assert_eq!(report.coverage.volatility_counts.get("low"), Some(&2));
    assert_eq!(report.coverage.direction_counts.get("up"), Some(&1));
    assert_eq!(report.v5.selected.as_ref().unwrap().sample_count, 1);
    assert_eq!(report.v6.selected, None);
    assert_eq!(report.paired.selected_v5.as_ref().unwrap().sample_count, 1);
    assert_eq!(report.paired.selected_v6.as_ref().unwrap().sample_count, 1);
    assert!(report.v5.readiness_delay_ms.p50.is_some());
    assert!(report.v6.readiness_delay_ms.p95.is_some());
    assert!(!report.pilot_72h.ready);
    assert!(!report.promotion_14d.ready);
    for expected in [
        "collection span",
        "duplicate rows",
        "late settlements",
        "flat settlements",
        "missing settlements",
        "timestamp mismatches",
        "session coverage",
        "volatility coverage",
    ] {
        assert!(
            report
                .promotion_14d
                .blockers
                .iter()
                .any(|blocker| blocker.contains(expected)),
            "missing blocker {expected}: {:?}",
            report.promotion_14d.blockers
        );
    }
    assert_eq!(report.source_sha256.len(), 4);
    assert!(
        report
            .source_sha256
            .values()
            .all(|hash| hash.starts_with("sha256:"))
    );
    assert!(!report.git_commit.trim().is_empty());
    fs::remove_dir_all(input).unwrap();
}

#[test]
fn cli_writes_report_without_mutating_the_input_directory() {
    let input = fixture_dir("cli");
    write_fixture(&input);
    let sentinel = input.join("joint_path_v6.json");
    fs::write(&sentinel, b"candidate-model-must-not-change\n").unwrap();
    let before = fs::read(&sentinel).unwrap();
    let output = input.parent().unwrap().join(format!(
        "dual-shadow-health-{}-{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));

    let command = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "crowd-entry-dual-shadow",
            "report",
            "--input-dir",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        command.status.success(),
        "{}",
        String::from_utf8_lossy(&command.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(
        report["schema_version"],
        serde_json::json!(DUAL_SHADOW_HEALTH_SCHEMA_VERSION)
    );
    assert_eq!(fs::read(&sentinel).unwrap(), before);
    fs::remove_file(output).unwrap();
    fs::remove_dir_all(input).unwrap();
}

#[test]
fn two_models_on_one_opportunity_count_as_one_independent_event_and_each_model_has_its_own_gate() {
    let input = fixture_dir("independence");
    write_fixture(&input);
    let settlements = input.join("dual_shadow_settlements_v1.csv");
    let text = fs::read_to_string(&settlements).unwrap().replace(
        "v1,s-v6,opp-1,v6_first_ready,10000,610000,620000,10000,false,100.0,101.0,, ,0.70,,,protocol",
        "v1,s-v6,opp-1,v6_first_ready,10000,610000,610002,2,true,100.0,101.0,true,,0.70,,0.09,protocol",
    );
    fs::write(&settlements, text).unwrap();

    let report = build_dual_shadow_health_report(&input, 1_400_000).unwrap();

    assert_eq!(report.v5.selected.as_ref().unwrap().sample_count, 1);
    assert_eq!(report.v6.selected.as_ref().unwrap().sample_count, 1);
    assert_eq!(report.counts.independent_scored_first_ready_events, 1);
    assert!(
        report
            .promotion_14d
            .blockers
            .iter()
            .any(|blocker| blocker.contains("v5 timely decisive first-ready samples 1/200"))
    );
    assert!(
        report
            .promotion_14d
            .blockers
            .iter()
            .any(|blocker| blocker.contains("v6 timely decisive first-ready samples 1/200"))
    );
    fs::remove_dir_all(input).unwrap();
}

fn write_fixture(input: &std::path::Path) {
    fs::create_dir_all(input).unwrap();
    fs::write(
        input.join("dual_shadow_evaluations_v1.csv"),
        concat!(
            "schema_version,evaluation_id,opportunity_id,episode_id,model,observed_at_ms,readiness,blockers_json,artifact_id,artifact_state,raw_p_up,calibrated_p_up,evaluation_latency_ms,session,volatility_bucket,data_quality,depth_behavior_json\n",
            "v1,e-v5,opp-1,episode-1,v5,10000,ready,[],v5,,0.60,0.58,40,asia,low,0.92,\n",
            "v1,e-v5,opp-1,episode-1,v5,10000,ready,[],v5,,0.60,0.58,40,asia,low,0.92,\n",
            "v1,e-v6,opp-1,episode-1,v6,10000,ready,[],v6,rejected,0.70,,55,asia,low,0.92,\n",
            "v1,e-v5-2,opp-2,episode-2,v5,20000,not_ready,[warmup],v5,,,,30,asia,low,0.80,\n",
            "v1,e-v6-2,opp-2,episode-2,v6,20000,ready,[],v6,rejected,0.62,,50,asia,low,0.80,\n",
        ),
    )
    .unwrap();
    fs::write(
        input.join("dual_shadow_first_ready_v1.csv"),
        concat!(
            "schema_version,freeze_id,settlement_id,opportunity_id,model,signal_ts_ms,target_ts_ms,trigger_price,p_up\n",
            "v1,f-v5,s-v5,opp-1,v5,10000,610000,100.0,0.58\n",
            "v1,f-v5,s-v5,opp-1,v5,10000,610000,100.0,0.58\n",
            "v1,f-v6,s-v6,opp-1,v6,10000,610000,100.0,0.70\n",
            "v1,f-flat,s-flat,opp-2,v5,20000,620000,100.0,0.51\n",
            "v1,f-missing,s-missing,opp-2,v6,20000,620000,100.0,0.62\n",
        ),
    )
    .unwrap();
    fs::write(
        input.join("dual_shadow_comparisons_v1.csv"),
        concat!(
            "schema_version,comparison_id,settlement_id,opportunity_id,signal_ts_ms,target_ts_ms,trigger_price,v5_freeze_id,v5_p_up,v6_freeze_id,v6_p_up\n",
            "v1,c-1,s-c1,opp-1,10000,610000,100.0,cf5-1,0.58,cf6-1,0.70\n",
            "v1,c-2,s-c2,opp-2,20000,620000,100.0,cf5-2,0.51,cf6-2,0.62\n",
        ),
    )
    .unwrap();
    fs::write(
        input.join("dual_shadow_settlements_v1.csv"),
        concat!(
            "schema_version,settlement_id,opportunity_id,freeze_kind,signal_ts_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,trigger_price,settlement_price,actual_up,v5_p_up,v6_p_up,v5_brier,v6_brier,price_protocol\n",
            "v1,s-v5,opp-1,v5_first_ready,10000,610000,610001,1,true,100.0,101.0,true,0.58,,0.1764,,protocol\n",
            "v1,s-v5,opp-1,v5_first_ready,10000,610000,610001,1,true,100.0,101.0,true,0.58,,0.1764,,protocol\n",
            "v1,s-v6,opp-1,v6_first_ready,10000,610000,620000,10000,false,100.0,101.0,, ,0.70,,,protocol\n",
            "v1,s-flat,opp-2,v5_first_ready,20000,620000,620001,1,true,100.0,100.0,,0.51,,,,protocol\n",
            "v1,s-c1,opp-1,comparison,10000,610000,610001,1,true,100.0,101.0,true,0.58,0.70,0.1764,0.09,protocol\n",
            "v1,s-c2,opp-2,comparison,20000,625000,625001,1,true,100.0,99.0,false,0.51,0.62,0.2601,0.3844,protocol\n",
        ),
    )
    .unwrap();
}

fn fixture_dir(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "crowd-entry-dual-shadow-report-{label}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}
