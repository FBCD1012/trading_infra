use std::{fs, process::Command};

#[test]
fn terminal_ui_renders_distinct_state_logos_with_plain_text_fallback() {
    let states = [
        "startup", "warmup", "ready", "live", "research", "paper", "degraded",
    ];
    let mut outputs = Vec::new();
    for state in states {
        let output = Command::new("bash")
            .args([
                "-c",
                &format!("source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_logo {state}"),
            ])
            .output()
            .expect("state logo should run");
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).expect("logo output utf8");
        assert!(text.contains(state), "missing state label {state}: {text}");
        outputs.push(text);
    }
    assert_eq!(
        outputs
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        states.len()
    );

    let fallback = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_logo unknown-state",
        ])
        .output()
        .expect("unknown logo state should fall back");
    assert!(fallback.status.success());
    assert!(
        String::from_utf8(fallback.stdout)
            .expect("fallback output utf8")
            .contains("unknown-state")
    );
}

#[test]
fn startup_scripts_wire_state_logos_at_runtime_boundaries() {
    let services = fs::read_to_string("scripts/start_services.sh").unwrap();
    let fast = fs::read_to_string("scripts/start_alpha_paper_fast.sh").unwrap();
    let paper = fs::read_to_string("scripts/start_alpha_paper_test.sh").unwrap();
    let display = fs::read_to_string("scripts/start_strategy_display.sh").unwrap();
    let edge = fs::read_to_string("scripts/watch_microstructure_edge.sh").unwrap();
    assert!(services.contains("ui_logo startup"));
    assert!(services.contains("ui_logo live"));
    assert!(fast.contains("ui_logo startup"));
    assert!(paper.contains("ui_logo paper"));
    assert!(display.contains("ui_logo startup"));
    assert!(edge.contains("ui_logo research"));
}

#[test]
fn research_session_script_has_reuse_and_cleanup_controls() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_research_session.sh"])
        .status()
        .expect("research session script should parse");
    assert!(status.success());
    let script = fs::read_to_string("scripts/start_research_session.sh")
        .expect("research session script should exist");
    assert!(script.contains("v1/liquidity/health"));
    assert!(script.contains("reuse"));
    assert!(script.contains("trap cleanup"));
    assert!(script.contains("WINDOW_HOURS"));
    assert!(script.contains("SLOT_HOURS"));
    assert!(script.contains("MIN_SAMPLES"));
    assert!(script.contains("watch_microstructure_edge.sh"));
}

#[test]
fn start_services_script_links_liquidity_service_to_strategy() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("liquidity-serve"));
    assert!(script.contains("--liquidity-snapshot-url"));
    assert!(script.contains("HEALTH_URL"));
    assert!(script.contains("trap cleanup"));
}

#[test]
fn clean_research_launcher_scopes_cleanup_and_targets_v3_data() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_clean_research.sh"])
        .status()
        .expect("clean research launcher should parse");
    assert!(status.success());

    let script = fs::read_to_string("scripts/start_clean_research.sh")
        .expect("clean research launcher should exist");
    assert!(script.contains("lsof"));
    assert!(script.contains("-d cwd"));
    assert!(script.contains("trading_s"));
    assert!(script.contains("target/(debug|release)/trading_system"));
    assert!(script.contains("alpha_context_markouts_v3.csv"));
    assert!(script.contains("scripts/start_services.sh"));
    assert!(script.contains("exec"));
    assert!(script.contains(r#"VERBOSE="${VERBOSE:-0}""#));
    assert!(script.contains(r"if ((${#EXTRA_ARGS[@]} > 0)); then"));
    assert!(script.contains(r#"service_args+=("${EXTRA_ARGS[@]}")"#));
}

#[test]
fn supervised_research_launcher_tracks_health_and_restarts_clean_runtime() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_research_supervised.sh"])
        .status()
        .expect("supervised research launcher should parse");
    assert!(status.success());

    let script = fs::read_to_string("scripts/start_research_supervised.sh")
        .expect("supervised research launcher should exist");
    assert!(script.contains("start_clean_research.sh"));
    assert!(script.contains("MAX_RESTARTS"));
    assert!(script.contains("HEALTH_INTERVAL_SEC"));
    assert!(script.contains("health_ok"));
    assert!(script.contains("refresh_health_cache"));
    assert!(script.contains("SNAPSHOT_URL"));
    assert!(script.contains("current_liquidity_health.json"));
    assert!(script.contains("current_liquidity_snapshot.json"));
    assert!(script.contains("mv \"$health_tmp\" \"$HEALTH_CACHE\""));
    assert!(script.contains("health_cache_mtime_epoch"));
    assert!(script.contains("supervisor_status.json"));
    assert!(script.contains("trap cleanup"));
    assert!(script.contains("wait \"$CHILD_PID\""));
    assert!(script.contains("mv \"$status_tmp\" \"$STATUS_FILE\""));
}

#[test]
fn shadow_queue_research_launcher_targets_v3_and_supervision() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_shadow_queue_research.sh"])
        .status()
        .expect("shadow queue launcher should parse");
    assert!(status.success());

    let script = fs::read_to_string("scripts/start_shadow_queue_research.sh")
        .expect("shadow queue launcher should exist");
    assert!(script.contains("start_research_supervised.sh"));
    assert!(script.contains("shadow_queue_orders_v3.csv"));
    assert!(script.contains("SUPERVISED"));
    assert!(script.contains("trap cleanup"));
}

#[test]
fn start_services_script_prints_current_module_data() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("print_existing_module_data"));
    assert!(script.contains("MODULE_HEALTH_CACHE"));
    assert!(script.contains("MODULE_SNAPSHOT_CACHE"));
    assert!(script.contains("CACHE_REFRESH_INTERVAL_SEC"));
    assert!(script.contains("refresh_module_cache_once"));
    assert!(script.contains("refresh_module_cache_loop"));
    assert!(script.contains("mv \"$health_tmp\" \"$MODULE_HEALTH_CACHE\""));
    assert!(script.contains("\"$MODULE_HEALTH_CACHE\" \"$MODULE_SNAPSHOT_CACHE\""));
    assert!(script.contains("CACHE_REFRESH_PID"));
    assert!(script.contains("alpha_paper_settlement_csv_path"));
    assert!(script.contains("alpha_event_liquidity_tape_csv_path"));
    assert!(script.contains("alpha_event_liquidity_summary_csv_path"));
    assert!(script.contains("microstructure_time_windows_csv_path"));
    assert!(script.contains("depth_delta_tape_csv_path"));
    assert!(script.contains("shadow_queue_orders_csv_path"));
    assert!(script.contains("纸面结算CSV"));
    assert!(script.contains("Alpha事件盘口Tape"));
    assert!(script.contains("Alpha事件盘口Summary"));
    assert!(script.contains("多窗口盘口CSV"));
    assert!(script.contains("DepthDelta盘口CSV"));
    assert!(script.contains("ShadowQueue盘口CSV"));
    assert!(script.contains("snapshot摘要"));
    assert!(script.contains("[记录] 纸面="));
    assert!(!script.contains("tail -n 5 \"$paper_csv\""));
}

#[test]
fn start_services_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_services.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn tail_strategy_analysis_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/tail_strategy_analysis.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn microstructure_edge_watch_script_has_valid_syntax_and_window_defaults() {
    let status = Command::new("bash")
        .args(["-n", "scripts/watch_microstructure_edge.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
    let script = fs::read_to_string("scripts/watch_microstructure_edge.sh")
        .expect("scripts/watch_microstructure_edge.sh should exist");
    assert!(
        script.contains("HEALTH_URL=\"${HEALTH_URL:-http://127.0.0.1:8787/v1/liquidity/health}\"")
    );
    assert!(script.contains("SLOT_HOURS=\"${SLOT_HOURS:-4}\""));
    assert!(script.contains("OFFSET_MAX_MINUTES=\"${OFFSET_MAX_MINUTES:-120}\""));
    assert!(script.contains("WINDOW_HOURS=\"${WINDOW_HOURS:-2}\""));
    assert!(script.contains("SETTLEMENT_DELAY_SEC=\"${SETTLEMENT_DELAY_SEC:-600}\""));
    assert!(script.contains("HEARTBEAT_SEC=\"${HEARTBEAT_SEC:-300}\""));
    assert!(script.contains("REPORT_BUDGET_BYTES=\"${REPORT_BUDGET_BYTES:-2147483648}\""));
    assert!(script.contains("MIN_SAMPLES=\"${MIN_SAMPLES:-20}\""));
    assert!(script.contains("STATE_FILE="));
    assert!(script.contains("HEALTH_URL="));
    assert!(script.contains("/v1/liquidity/health"));
    assert!(script.contains("persist_state"));
    assert!(script.contains("wait_until"));
    assert!(script.contains("microstructure-edge"));
    assert!(script.contains("--schedule-seed"));
    assert!(script.contains("--slot-start-ms"));
    assert!(script.contains("--random-offset-minutes"));
    assert!(script.contains("--window-start-ms"));
    assert!(script.contains("--window-end-ms"));
    assert!(script.contains("--settlement-delay-sec"));
    assert!(script.contains("--finalized-at-ms"));
    assert!(script.contains("CLUSTER_GAP_SEC=\"${CLUSTER_GAP_SEC:-15}\""));
    assert!(script.contains("--cluster-gap-sec"));
    assert!(script.contains("--output-json"));
    assert!(script.contains("gzip -f \"$output_json\""));
    assert!(script.contains("prune_compressed_reports"));
    assert!(!script.contains("--recent-hours"));
    assert!(!script.contains("--window-hours"));
}

#[test]
fn alpha_strategy_test_script_has_ten_minute_and_compressed_report_defaults() {
    let status = Command::new("bash")
        .args(["-n", "scripts/test_alpha_strategies.sh"])
        .status()
        .expect("alpha strategy test script should parse");
    assert!(status.success());
    let script = fs::read_to_string("scripts/test_alpha_strategies.sh")
        .expect("alpha strategy test script should exist");
    assert!(script.contains("HORIZON_SEC=\"${HORIZON_SEC:-600}\""));
    assert!(script.contains("PAYOUT_R=\"${PAYOUT_R:-0.8}\""));
    assert!(script.contains("CLUSTER_GAP_SEC=\"${CLUSTER_GAP_SEC:-5}\""));
    assert!(script.contains("--cluster-gap-sec"));
    assert!(script.contains("RECENT_HOURS=\"${RECENT_HOURS:-6}\""));
    assert!(script.contains("MIN_SAMPLES=\"${MIN_SAMPLES:-10}\""));
    assert!(script.contains("--selected-only"));
    assert!(script.contains("--output-json"));
    assert!(script.contains("gzip -f \"$output_json\""));
    assert!(script.contains("alpha_strategy_test_"));
    assert!(script.contains("LIVE=\"${LIVE:-0}\""));
    assert!(script.contains("POLL_SEC=\"${POLL_SEC:-60}\""));
    assert!(script.contains("REPORT_INTERVAL_SEC=\"${REPORT_INTERVAL_SEC:-600}\""));
    assert!(script.contains("while true"));
}

#[test]
fn start_strategy_display_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_strategy_display.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn binance_network_probe_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/binance_network_probe.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn start_alpha_paper_fast_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_alpha_paper_fast.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn start_alpha_paper_fast_uses_network_probe_env() {
    let script = fs::read_to_string("scripts/start_alpha_paper_fast.sh")
        .expect("scripts/start_alpha_paper_fast.sh should exist");

    assert!(script.contains("scripts/binance_network_probe.sh --export-file"));
    assert!(script.contains("source \"$env_file\""));
    assert!(script.contains("scripts/start_alpha_paper_test.sh"));
}

#[test]
fn start_strategy_display_defaults_to_error_logs() {
    let script = fs::read_to_string("scripts/start_strategy_display.sh")
        .expect("scripts/start_strategy_display.sh should exist");

    assert!(script.contains("RUST_LOG=\"${RUST_LOG:-error}\""));
}

#[test]
fn start_services_script_avoids_empty_array_expansion_under_nounset() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(!script.contains("\"${CARGO_ARGS[@]}\""));
}

#[test]
fn start_services_script_defaults_to_clean_terminal_output() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("QUIET_TICKS=\"${QUIET_TICKS:-1}\""));
    assert!(script.contains("RUST_LOG=\"${RUST_LOG:-error}\""));
    assert!(script.contains("--quiet-startup"));
    assert!(script.contains("cargo build"));
    assert!(!script.contains("cargo run"));
}

#[test]
fn startup_scripts_share_terminal_ui_helper() {
    for path in [
        "scripts/start_services.sh",
        "scripts/start_strategy_display.sh",
        "scripts/start_alpha_paper_test.sh",
        "scripts/start_alpha_paper_fast.sh",
    ] {
        let script = fs::read_to_string(path).expect("startup script should exist");
        assert!(
            script.contains("scripts/lib/terminal_ui.sh"),
            "{path} should source the shared terminal UI"
        );
    }
}

#[test]
fn terminal_ui_respects_plain_text_and_forced_color_modes() {
    let plain = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_status ready '服务已就绪'",
        ])
        .output()
        .expect("plain terminal helper should run");
    assert!(plain.status.success());
    let plain = String::from_utf8(plain.stdout).expect("plain output utf8");
    assert_eq!(plain, "[OK] 服务已就绪\n");
    assert!(!plain.contains('\u{1b}'));

    let colored = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; FORCE_COLOR=1 ui_status ready '服务已就绪'",
        ])
        .output()
        .expect("colored terminal helper should run");
    assert!(colored.status.success());
    let colored = String::from_utf8(colored.stdout).expect("colored output utf8");
    assert!(colored.contains("\u{1b}["));
    assert!(colored.contains("[OK]"));
    assert!(colored.contains("服务已就绪"));
}

#[test]
fn default_startup_uses_compact_data_and_record_summaries() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("[数据] 盘口="));
    assert!(script.contains("[记录] 纸面="));
    assert!(script.contains("if [[ \"$VERBOSE\" == \"1\" ]]"));
}

#[test]
fn terminal_ui_renders_large_ascii_banner_with_plain_fallback() {
    let plain = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_banner",
        ])
        .output()
        .expect("plain banner should run");
    assert!(plain.status.success());
    let plain = String::from_utf8(plain.stdout).expect("banner utf8");
    assert!(plain.lines().count() >= 9);
    assert!(plain.contains("____"));
    assert!(plain.contains("BTC ALPHA PAPER"));
    assert!(!plain.contains("BANNER"));
    assert!(!plain.contains('\u{1b}'));

    let colored = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; FORCE_COLOR=1 ui_banner",
        ])
        .output()
        .expect("colored banner should run");
    assert!(colored.status.success());
    assert!(
        String::from_utf8(colored.stdout)
            .expect("colored banner utf8")
            .contains("\u{1b}[")
    );
}

#[test]
fn default_runtime_startup_hides_internal_sample_reference() {
    let app = fs::read_to_string("src/app.rs").expect("src/app.rs should exist");

    assert!(app.contains("Live={} | Paper={} | Research={}"));
    assert!(!app.contains("启动历史种子"));
    assert!(!app.contains("样本参考："));
}
