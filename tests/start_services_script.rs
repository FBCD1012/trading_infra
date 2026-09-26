use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
fn retired_m4_launcher_is_absent() {
    let path = Path::new("scripts/start_ten_minute_m4_shadow.sh");
    assert!(!path.exists());
}

#[test]
fn production_research_launchers_share_one_binance_rest_gateway() {
    for path in [
        "scripts/start_ten_minute_path_structure_live.sh",
        "scripts/start_clean_research.sh",
        "scripts/start_research_supervised.sh",
        "scripts/start_all_strategy_research.sh",
        "scripts/start_all_research.sh",
    ] {
        let script = fs::read_to_string(path).unwrap();
        assert!(
            script.contains("scripts/lib/binance_rest_gateway.sh"),
            "{path} must source the shared gateway lifecycle helper"
        );
        assert!(
            !script.contains("ALLOW_DIRECT_BINANCE_REST"),
            "{path} must not expose a direct Binance REST escape hatch"
        );
    }

    let helper = fs::read_to_string("scripts/lib/binance_rest_gateway.sh").unwrap();
    for contract in [
        "binance_rest_gateway_ensure",
        "binance_rest_gateway_stop_owned",
        "binance-rest-gateway-v2",
        "cooldown_until_ms",
        "BINANCE_REST_GATEWAY_URL",
    ] {
        assert!(
            helper.contains(contract),
            "missing gateway contract: {contract}"
        );
    }
}

#[test]
fn shock_oos_launcher_keeps_multilane_cli_alive_while_admission_is_closed() {
    let launcher = fs::read_to_string("scripts/start_shock_candidate_oos_live.sh").unwrap();
    let helper = fs::read_to_string("scripts/lib/shock_oos_supervisor.sh").unwrap();
    for required in [
        "shock_oos_health_probe",
        "SHOCK_OOS_DEGRADED_GRACE_MS",
        "SHOCK_OOS_RECOVERY_STABLE_MS",
        "shock_oos_read_state",
        "start_health_supervisor",
        "start_oos",
        "start_owned_liquidity",
        "liquidity_restart_attempt",
        "oos_restart_attempt",
        "多链CLI已启动",
        "Raw Tape进程退出",
        "/v1/liquidity/health",
        "/v2/liquidity/health",
        "/v1/status",
    ] {
        assert!(
            launcher.contains(required) || helper.contains(required),
            "missing Shock OOS supervision contract: {required}"
        );
    }
    assert!(launcher.contains("start_health_supervisor\nstart_oos"));
    assert_eq!(
        launcher.matches("stop_process_trees_parallel 30").count(),
        1,
        "OOS may be stopped only by the final shared-deadline cleanup"
    );
    assert!(!launcher.contains("联合OOS停止派生样本"));
    assert!(!launcher.contains("shock_oos_gate_line"));
    assert!(!launcher.contains("实时成交源持续不可用，停止OOS"));
    let oos = fs::read_to_string("crates/trading-research/src/bin/shock_candidate_oos.rs").unwrap();
    assert!(
        oos.contains("emit_progress_snapshot("),
        "closed admission must still render the authoritative multi-lane snapshot"
    );
    for path in [
        "scripts/start_shock_candidate_oos_live.sh",
        "scripts/lib/shock_oos_supervisor.sh",
    ] {
        let output = Command::new("bash").args(["-n", path]).output().unwrap();
        assert!(
            output.status.success(),
            "{path}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn shock_oos_launcher_uses_one_parallel_shutdown_deadline() {
    let launcher = fs::read_to_string("scripts/start_shock_candidate_oos_live.sh").unwrap();
    let helper = fs::read_to_string("scripts/lib/process_tree.sh").unwrap();

    assert!(
        helper.contains("stop_process_trees_parallel"),
        "the shared helper must expose one bounded parallel tree shutdown"
    );
    assert!(
        launcher.contains("stop_process_trees_parallel"),
        "Shock OOS cleanup must use the shared parallel shutdown"
    );
    assert_eq!(
        launcher.matches("stop_process_tree \"").count(),
        0,
        "Shock OOS cleanup must not accumulate per-process grace periods"
    );
}

#[test]
fn m4_future_oos_launcher_is_prebuilt_isolated_and_fail_closed() {
    let path = "scripts/start_ten_minute_m4_future_oos.sh";
    let script = fs::read_to_string(path).expect("M4 future OOS launcher should exist");
    for required in [
        "target/release/trading_research",
        "ten-minute-m4 oos init",
        "ten-minute-m4 oos update",
        "ten_minute_m4_dashboard.py",
        "m4_future_oos_dashboard_cursor_v1.txt",
        "m2_live_shadow_state_v1.json",
        "ten_minute_m2_future_oos_v3",
        "m4_dual_head_blended_model_v3.json",
        "ten_minute_m4_future_oos_v1",
        "--source-dir",
        "--model",
        "--output-dir",
        "--interval-sec",
        "--once",
        "scripts/lib/oos_supervisor.sh",
        "oos_supervisor_init",
        "RESEARCH ONLY",
        "NO TRADE",
    ] {
        assert!(
            script.contains(required),
            "missing launcher contract: {required}"
        );
    }
    assert!(!script.contains("cargo build"));
    assert!(!script.contains("ten-minute-m4 oos status"));
    assert!(!script.contains("post-pair"));
    assert!(!script.contains("train-post-pair"));
}

#[test]
fn settlement_panel_defaults_to_kernel_for_all_supported_lanes() {
    let script = fs::read_to_string("scripts/start_services.sh").unwrap();
    assert!(
        script.contains(
            "settlement_modes=\"ten_minute_pricing=kernel,poly_two_leg=kernel,cross_market_probability=kernel,alpha_context=kernel,alpha_paper=kernel,microstructure=kernel,crowd_entry_forecast=kernel\""
        ),
        "settlement panel must not advertise retired legacy ownership"
    );
    assert!(
        script.contains("\"crowd_entry_forecast\""),
        "settlement panel must include the Crowd Entry lane"
    );
    assert!(
        script.contains("modes = {lane: \"kernel\" for lane in lane_names}"),
        "settlement panel parser must use Kernel as its compatibility default"
    );
}

#[test]
fn path_shape_oos_launcher_is_separate_from_directional_models() {
    let script = Path::new("scripts/start_path_shape_oos.sh");
    let syntax = Command::new("bash")
        .args(["-n", script.to_str().unwrap()])
        .output()
        .expect("check Path-Shape launcher syntax");
    assert!(
        syntax.status.success(),
        "{}",
        String::from_utf8_lossy(&syntax.stderr)
    );

    let source = fs::read_to_string(script).unwrap();
    for required in [
        "ten-minute-path-risk oos init-structural",
        "start_ten_minute_path_risk.sh",
        "target/release/trading_research",
        "ten_minute_path_shape_oos_v1",
        "RESEARCH ONLY",
        "NO TRADE",
    ] {
        assert!(
            source.contains(required),
            "missing launcher contract: {required}"
        );
    }
    for forbidden in [
        "ten-minute-m2",
        "M2-Z",
        "M3",
        "start_all_strategy_research.sh",
        "start_ten_minute_pricing_display.sh",
    ] {
        assert!(
            !source.contains(forbidden),
            "Path-Shape launcher references directional runtime: {forbidden}"
        );
    }
}

#[test]
fn lead5m_future_oos_launcher_reuses_existing_poly_markouts_and_release_binary() {
    let script = Path::new("scripts/start_lead5m_future_oos.sh");
    let syntax = Command::new("bash")
        .args(["-n", script.to_str().unwrap()])
        .output()
        .expect("check Lead5m launcher syntax");
    assert!(
        syntax.status.success(),
        "{}",
        String::from_utf8_lossy(&syntax.stderr)
    );

    let root = std::env::temp_dir().join(format!(
        "lead5m-launcher-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&root).unwrap();
    let poly = root.join("poly.csv");
    let output_dir = root.join("future");
    fs::write(&poly, "header\n").unwrap();

    let missing = Command::new("bash")
        .arg(script)
        .args([
            "--binary",
            root.join("missing-binary").to_str().unwrap(),
            "--poly-markouts",
            poly.to_str().unwrap(),
            "--output-dir",
            output_dir.to_str().unwrap(),
            "--once",
        ])
        .output()
        .expect("missing release binary check");
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("release binary"));

    let calls = root.join("calls.log");
    let fake_binary = root.join("trading_system");
    fs::write(
        &fake_binary,
        format!(
            "#!/usr/bin/env bash\nprintf '%s\\n' \"$*\" >> '{}'\n",
            calls.display()
        ),
    )
    .unwrap();
    let mut permissions = fs::metadata(&fake_binary).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&fake_binary, permissions).unwrap();

    let run = Command::new("bash")
        .arg(script)
        .args([
            "--binary",
            fake_binary.to_str().unwrap(),
            "--poly-markouts",
            poly.to_str().unwrap(),
            "--output-dir",
            output_dir.to_str().unwrap(),
            "--interval-sec",
            "1",
            "--once",
        ])
        .output()
        .expect("one-shot Lead5m launcher");
    assert!(
        run.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let calls = fs::read_to_string(calls).unwrap();
    let calls = calls.lines().collect::<Vec<_>>();
    assert_eq!(calls.len(), 2, "update and one read-only status only");
    assert!(calls[0].contains("ten-minute-m0-lead5m-oos update"));
    assert!(calls[0].contains(poly.to_str().unwrap()));
    assert!(calls[0].contains(output_dir.to_str().unwrap()));
    assert!(calls[1].contains("ten-minute-m0-lead5m-oos status"));
    assert!(!calls.iter().any(|call| call.contains(" init")));

    let source = fs::read_to_string(script).unwrap();
    for required in [
        "scripts/lib/oos_supervisor.sh",
        "oos_supervisor_init",
        "interruptible_sleep",
        "target/release/trading_research",
    ] {
        assert!(
            source.contains(required),
            "missing launcher contract: {required}"
        );
    }
    for forbidden in [
        "cargo ",
        "liquidity-serve",
        "crowd-entry-forecast",
        " paper",
        " live",
    ] {
        assert!(
            !source.to_lowercase().contains(forbidden),
            "launcher contains forbidden behavior: {forbidden}"
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn alpha_research_watcher_reports_csv_state_only_when_it_changes() {
    let output = Command::new("bash")
        .args([
            "-c",
            "export ALPHA_RESEARCH_WATCHER_LIBRARY_ONLY=1 NO_COLOR=1 CSV_PATH=logs/alpha_context_markouts_v4.csv; source scripts/test_alpha_strategies.sh; alpha_research_csv_status waiting 0; alpha_research_csv_status waiting 0; alpha_research_csv_status ready 4; alpha_research_csv_status ready 5",
        ])
        .output()
        .expect("alpha research watcher state helper should run");

    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("watcher status output utf8");
    let lines = text.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2, "state should print once per transition");
    assert_eq!(
        lines[0],
        "[..] Alpha Context · KERNEL 收集中 · CSV 待首笔结算 · logs/alpha_context_markouts_v4.csv"
    );
    assert_eq!(
        lines[1],
        "[OK] Alpha Context · CSV 已就绪 · rows=4 · logs/alpha_context_markouts_v4.csv"
    );
    assert!(!text.contains("等待 logs/alpha_context_markouts_v4.csv 生成"));
}

#[test]
fn terminal_ui_renders_fbcd_brand_as_static_ascii_without_motion() {
    let plain = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_brand_intro",
        ])
        .output()
        .expect("plain FBCD brand should run");
    assert!(plain.status.success());
    let plain = String::from_utf8(plain.stdout).expect("brand output utf8");
    assert!(plain.is_ascii());
    assert!(plain.contains("/ ____// __ )/ ____// __"));
    assert!(plain.contains("// EVENT HORIZON"));
    assert!(plain.contains("ALPHA + SETTLEMENT CONTROL SYSTEM"));
    assert!(!plain.contains('\u{1b}'));
    for forbidden in [
        "\u{1b}[?1049h",
        "\u{1b}[2J",
        "\u{1b}[5;",
        "\u{1b}[10;r",
        "\u{1b}[?25l",
    ] {
        assert!(
            !plain.contains(forbidden),
            "plain output contained {forbidden:?}"
        );
    }

    let colored = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; FORCE_COLOR=1 ui_brand_intro",
        ])
        .output()
        .expect("colored FBCD brand should run");
    assert!(colored.status.success());
    let colored = String::from_utf8(colored.stdout).expect("colored brand output utf8");
    assert!(colored.contains("\u{1b}[1;38;5;48m"));
    for forbidden in [
        "\u{1b}[?1049h",
        "\u{1b}[2J",
        "\u{1b}[5;",
        "\u{1b}[10;r",
        "\u{1b}[?25l",
    ] {
        assert!(
            !colored.contains(forbidden),
            "redirected colored output contained {forbidden:?}"
        );
    }
}

#[test]
fn terminal_ui_dashboard_sticks_without_blink_and_restores_once() {
    let output = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; export FORCE_COLOR=1 FBCD_FORCE_DASHBOARD=1 FBCD_SCAN_DELAY_SEC=0 FBCD_FLASH_DELAY_SEC=0; ui_brand_intro; ui_restore_terminal; ui_restore_terminal",
        ])
        .output()
        .expect("forced FBCD dashboard should run");
    assert!(output.status.success());
    let output = String::from_utf8(output.stdout).expect("dashboard output utf8");

    let sequences = [
        "\u{1b}[?1049h",
        "\u{1b}[2J\u{1b}[H",
        "\u{1b}[10;r",
        "\u{1b}[10;1H",
        "\u{1b}[r",
        "\u{1b}[25m",
        "\u{1b}[?25h",
        "\u{1b}[?1049l",
    ];
    let mut previous = 0;
    for sequence in sequences {
        let position = output[previous..]
            .find(sequence)
            .map(|offset| previous + offset)
            .unwrap_or_else(|| panic!("dashboard output missing {sequence:?}"));
        previous = position + sequence.len();
    }
    assert!(
        !output.contains("\u{1b}[5m"),
        "dashboard must not use ANSI blink"
    );
    assert!(
        !output.contains("\u{1b}[5;1;38"),
        "dashboard must not combine blink with its phosphor style"
    );
    assert_eq!(output.matches("\u{1b}[?1049l").count(), 1);
}

#[test]
fn terminal_ui_brand_sweep_moves_soft_peak_from_left_to_right() {
    let output = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; export FORCE_COLOR=1; ui_build_brand_sweep_frame 8; printf '%s\n--NEXT--\n' \"$UI_SWEEP_FRAME\"; ui_build_brand_sweep_frame 24; printf '%s' \"$UI_SWEEP_FRAME\"",
        ])
        .output()
        .expect("deterministic FBCD sweep frames should run");
    assert!(
        output.status.success(),
        "frame builder failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = String::from_utf8(output.stdout).expect("sweep frame output utf8");
    let (left_frame, right_frame) = output
        .split_once("\n--NEXT--\n")
        .expect("two sweep frames should be separated");

    fn first_row(frame: &str) -> &str {
        let start_marker = "\u{1b}[1;1H";
        let end_marker = "\u{1b}[2;1H";
        let start = frame.find(start_marker).expect("frame row 1") + start_marker.len();
        let end = frame[start..].find(end_marker).expect("frame row 2") + start;
        &frame[start..end]
    }

    let peak = "\u{1b}[1;38;5;48m";
    let left_peak = first_row(left_frame)
        .find(peak)
        .expect("left frame bright peak");
    let right_peak = first_row(right_frame)
        .find(peak)
        .expect("right frame bright peak");
    assert!(
        right_peak > left_peak,
        "later phase must move the bright peak rightward"
    );

    for frame in [left_frame, right_frame] {
        assert!(frame.starts_with("\u{1b}[s\u{1b}[1;1H"));
        assert!(frame.ends_with("\u{1b}[u"));
        assert!(frame.contains("\u{1b}[38;5;22m"));
        assert!(frame.contains("\u{1b}[38;5;28m"));
        assert!(frame.contains("\u{1b}[38;5;40m"));
        assert!(frame.contains(peak));
        assert!(frame.contains("\u{1b}[8;1H\u{1b}[38;5;65m"));
        assert!(!frame.contains("\u{1b}[2J"));
        assert!(!frame.contains("\u{1b}[5m"));
        assert!(!frame.contains("\u{1b}[5;1;38"));
    }
}

#[test]
fn terminal_ui_dashboard_runs_one_sweep_renderer_and_stops_it() {
    let output = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; export FORCE_COLOR=1 FBCD_FORCE_DASHBOARD=1 FBCD_SWEEP_FRAME_SEC=0.01; ui_enter_dashboard; ui_activate_log_region; ui_start_brand_sweep; first=\"$UI_SWEEP_PID\"; ui_start_brand_sweep; second=\"$UI_SWEEP_PID\"; sleep 0.15; ui_restore_terminal; if kill -0 \"$first\" 2>/dev/null; then state=LIVE; else state=STOPPED; fi; printf '\nCHECK:%s:%s:%s\n' \"$first\" \"$second\" \"$state\"",
        ])
        .output()
        .expect("FBCD sweep renderer lifecycle should run");
    assert!(
        output.status.success(),
        "renderer lifecycle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = String::from_utf8(output.stdout).expect("renderer lifecycle output utf8");
    let check = output
        .lines()
        .find(|line| line.starts_with("CHECK:"))
        .expect("renderer lifecycle check line");
    let fields = check.split(':').collect::<Vec<_>>();
    assert_eq!(fields.len(), 4);
    assert!(!fields[1].is_empty(), "renderer PID must be recorded");
    assert_eq!(fields[1], fields[2], "renderer must only start once");
    assert_eq!(fields[3], "STOPPED");
    assert!(
        output.matches("\u{1b}[s\u{1b}[1;1H").count() >= 2,
        "renderer must emit multiple continuous sweep frames"
    );
    assert_eq!(output.matches("\u{1b}[?1049l").count(), 1);
    assert!(!output.contains("\u{1b}[5m"));
    assert!(!output.contains("\u{1b}[5;1;38"));
}

#[test]
fn terminal_dashboard_serializes_interactive_service_output_before_any_ui() {
    let services =
        fs::read_to_string("scripts/start_services.sh").expect("services launcher should exist");
    let terminal_ui =
        fs::read_to_string("scripts/lib/terminal_ui.sh").expect("terminal UI should exist");

    assert!(!services.contains("ORIGINAL_ARGS"));
    assert!(services.contains("start_services.sh\" \"$@\""));
    assert!(services.contains("FBCD_DASHBOARD_CHILD"));
    assert!(services.contains("lib/terminal_dashboard.py"));
    assert!(services.contains("python3 \"$DASHBOARD_RENDERER\" --"));
    assert!(services.contains("FBCD_DISABLE_DASHBOARD=1"));
    assert!(services.contains("${FBCD_DASHBOARD_CHILD:-0}"));

    let renderer = services
        .find("python3 \"$DASHBOARD_RENDERER\" --")
        .expect("renderer re-exec");
    let first_ui = services
        .find("ui_brand_intro")
        .expect("plain fallback brand");
    assert!(
        renderer < first_ui,
        "renderer must own the TTY before any UI output"
    );

    let dashboard_guard = terminal_ui
        .split("terminal_dashboard_enabled()")
        .nth(1)
        .expect("dashboard eligibility function")
        .split("ui_color()")
        .next()
        .expect("dashboard eligibility body");
    assert!(dashboard_guard.contains("FBCD_DISABLE_DASHBOARD"));

    let brand_intro = terminal_ui
        .split("ui_brand_intro()")
        .nth(1)
        .expect("brand intro function")
        .split("ui_self_check()")
        .next()
        .expect("brand intro body");
    assert!(
        !brand_intro.contains("ui_start_brand_sweep"),
        "legacy shell intro must not spawn another terminal writer"
    );
}

#[test]
fn terminal_dashboard_wrapper_preserves_cli_arguments_without_recursion() {
    let output = Command::new("bash")
        .arg("scripts/start_services.sh")
        .arg("--help")
        .env("FBCD_FORCE_DASHBOARD", "1")
        .env("FBCD_SWEEP_FRAME_SEC", "0.005")
        .output()
        .expect("forced dashboard help should run");

    assert!(
        output.status.success(),
        "dashboard help failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("dashboard help output utf8");
    assert!(stdout.contains("Usage:\n  scripts/start_services.sh [options]"));
    assert!(stdout.contains("FBCD // EVENT HORIZON"));
    assert_eq!(stdout.matches("\u{1b}[?1049h").count(), 1);
    assert_eq!(stdout.matches("\u{1b}[?1049l").count(), 1);
}

#[test]
fn terminal_ui_self_check_rows_use_plain_text_and_semantic_colors() {
    let plain = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_self_check 01 'MARKET FEED' ready LINKED",
        ])
        .output()
        .expect("plain self-check should run");
    assert!(plain.status.success());
    assert_eq!(
        String::from_utf8(plain.stdout).expect("plain self-check utf8"),
        "[01] MARKET FEED ................. LINKED\n"
    );

    let colored = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; export FORCE_COLOR=1; ui_self_check 01 FEED ready LINKED; ui_self_check 02 ALPHA wait CHECK; ui_self_check 03 TRACE error FAILED",
        ])
        .output()
        .expect("colored self-check should run");
    assert!(colored.status.success());
    let colored = String::from_utf8(colored.stdout).expect("colored self-check utf8");
    assert!(colored.contains("\u{1b}[1;38;5;48mLINKED\u{1b}[0m"));
    assert!(colored.contains("\u{1b}[38;5;179mCHECK\u{1b}[0m"));
    assert!(colored.contains("\u{1b}[1;38;5;203mFAILED\u{1b}[0m"));
    assert!(!colored.contains("\u{1b}[?25l"));
}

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
    assert!(services.contains("ui_brand_intro"));
    assert!(services.contains("ui_restore_terminal"));
    let cleanup_trap = services
        .find("trap 'cleanup 130' INT")
        .expect("cleanup trap must be installed");
    let brand_intro = services
        .find("ui_brand_intro")
        .expect("top-level brand intro must be wired");
    assert!(
        cleanup_trap < brand_intro,
        "terminal cleanup trap must be installed before dashboard entry"
    );
    assert!(
        services.contains(
            "if [[ \"${BTC_ALPHA_PARENT_SESSION:-0}\" != \"1\" ]] \\\n  && [[ \"${FBCD_DASHBOARD_CHILD:-0}\" != \"1\" ]]; then\n  ui_brand_intro"
        )
    );
    assert!(services.contains("ui_panel \"LIQUIDITY\""));
    assert!(services.contains("ui_panel \"ALPHA\""));
    assert!(services.contains("FEED_CHECK_STATE"));
    assert!(services.contains("ALPHA_CHECK_STATE"));
    assert!(services.contains("SETTLEMENT_CHECK_STATE"));
    assert!(services.contains("TRACE_CHECK_STATE"));
    assert!(services.contains("ui_self_check \"01\" \"MARKET FEED\""));
    assert!(services.contains("ui_self_check \"02\" \"ALPHA CORE\""));
    assert!(services.contains("ui_self_check \"03\" \"SETTLEMENT CORE\""));
    assert!(services.contains("ui_self_check \"04\" \"TRACE SYSTEM\""));
    assert!(services.contains("is_running \"$STRATEGY_PID\""));
    assert!(services.contains("settlement-trace"));
    assert!(services.contains("BYPASSED"));
    assert!(fast.contains("ui_logo startup"));
    assert!(paper.contains("ui_logo paper"));
    assert!(display.contains("ui_logo startup"));
    assert!(edge.contains("ui_logo research"));
}

#[test]
fn clean_research_launcher_composes_one_service_panel_dashboard() {
    let clean = fs::read_to_string("scripts/start_clean_research.sh").unwrap();
    let services = fs::read_to_string("scripts/start_services.sh").unwrap();
    let polymarket = fs::read_to_string("scripts/start_polymarket_probability.sh").unwrap();

    assert!(clean.contains("ui_session_header \"RESEARCH SESSION\""));
    assert!(clean.contains("export BTC_ALPHA_PARENT_SESSION=1"));
    assert!(clean.contains("ui_panel \"POLYMARKET\""));
    assert!(services.contains("ui_panel \"LIQUIDITY\""));
    assert!(services.contains("ui_panel \"ALPHA\""));
    assert!(services.contains("ui_panel \"STORAGE\""));
    assert!(polymarket.contains("BTC_ALPHA_PARENT_SESSION"));
    assert!(!clean.contains("ui_logo startup"));
    assert!(clean.contains("BTCUSDT PERPETUAL | research runtime"));
}

#[test]
fn clean_research_launcher_builds_once_and_reuses_one_binary() {
    let clean = fs::read_to_string("scripts/start_clean_research.sh")
        .expect("clean research launcher should exist");
    let services =
        fs::read_to_string("scripts/start_services.sh").expect("service launcher should exist");

    assert!(clean.contains("SHARED_BIN_PATH"));
    assert!(clean.contains("cargo build"));
    assert!(clean.contains("TRADING_SYSTEM_BIN_PATH=\"$SHARED_BIN_PATH\""));
    let shared_build = clean.find("cargo build").expect("shared build");
    let services_start = clean
        .find("bash scripts/start_services.sh")
        .expect("services start");
    let poly_start = clean
        .find("bash scripts/start_polymarket_probability.sh")
        .expect("Polymarket start");
    assert!(shared_build < services_start);
    assert!(shared_build < poly_start);

    assert!(services.contains("TRADING_SYSTEM_BIN_PATH"));
    assert!(services.contains("复用已构建 trading_system"));
}

#[test]
fn all_strategy_research_launcher_uses_one_window_finalizer() {
    let path = "scripts/start_all_strategy_research.sh";
    let status = Command::new("bash")
        .args(["-n", path])
        .status()
        .expect("all-strategy research launcher should parse");
    assert!(status.success());

    let script = fs::read_to_string(path).expect("all-strategy launcher should exist");
    assert!(script.contains("start_research_supervised.sh"));
    assert!(!script.contains("test_alpha_strategies.sh"));
    assert!(!script.contains("ALPHA_WATCH_PID"));
    assert!(script.contains("watch_microstructure_edge.sh"));
    assert!(script.contains("WINDOW_HOURS=2"));
    assert!(script.contains("SLOT_HOURS=2"));
    assert!(script.contains("GENERATION_ID=\"$SESSION_ID\""));
    assert!(script.contains("SUPERVISOR_STATUS_FILE"));
    assert!(script.contains("\"state\":\"running\""));
    assert!(script.contains("OLD_LISTENER_PID"));
    assert!(script.contains("NEW_LISTENER_PID"));
    assert!(script.contains("trap 'cleanup 130' INT"));
    assert!(script.contains("source scripts/lib/process_tree.sh"));
    assert!(script.contains("request_process_stop \"$SUPERVISOR_PID\""));
    assert!(script.contains("force_and_reap_process \"$SUPERVISOR_PID\""));
    assert!(script.contains("begin_process_cleanup"));
    let supervisor_stop = script
        .find("request_process_stop \"$SUPERVISOR_PID\"")
        .expect("supervisor stop must be present");
    let watcher_stop = script
        .find("request_process_stop \"$MICRO_WATCH_PID\"")
        .expect("watcher stop must be present");
    assert!(
        supervisor_stop < watcher_stop,
        "supervisor must stop before watchers so it cannot restart the runtime"
    );
    assert!(script.contains("DISCOVERY + FROZEN VALIDATION"));
    assert!(script.contains("Paper/Live unchanged"));
}

#[test]
fn all_strategy_research_launcher_safely_replaces_a_second_live_session() {
    let script = fs::read_to_string("scripts/start_all_strategy_research.sh")
        .expect("all-strategy launcher should exist");
    assert!(script.contains("source scripts/lib/single_instance.sh"));
    assert!(script.contains("ALL_STRATEGY_LOCK_DIR"));
    assert!(script.contains("replace_live_single_instance_lock"));
    assert!(script.contains("TAKEOVER_GRACE_SEC"));
    assert!(script.contains("release_single_instance_lock"));

    let root = std::env::temp_dir().join(format!(
        "trading-system-all-strategy-lock-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("temporary lock root");
    let lock_dir = root.join("all-strategy.lock");
    let probe = format!(
        r#"source scripts/lib/single_instance.sh
mkdir -p "{lock}"
printf '%s\n' "$$" > "{lock}/pid"
if acquire_single_instance_lock "{lock}" bash; then
  exit 9
else
  status=$?
fi
[[ "$status" == "2" ]]
[[ "$(cat "{lock}/pid")" == "$$" ]]
"#,
        lock = lock_dir.display()
    );
    let status = Command::new("bash")
        .args(["-c", &probe])
        .status()
        .expect("single-instance probe should run");
    assert!(status.success(), "a live owner must keep the lock");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn all_strategy_research_builds_before_starting_health_supervision() {
    let script = fs::read_to_string("scripts/start_all_strategy_research.sh")
        .expect("all-strategy launcher should exist");
    let runtime_build = script
        .find("cargo build --release --quiet --bin trading_system")
        .expect("runtime build");
    let research_build = script
        .find("cargo build --release --quiet --bin trading_research --features research-cli")
        .expect("research build");
    let supervisor = script
        .find("bash scripts/start_research_supervised.sh")
        .expect("supervisor start");
    assert!(
        runtime_build < supervisor && research_build < supervisor,
        "both binaries must finish before health polling"
    );
    assert!(script.contains("TRADING_SYSTEM_BIN_PATH=\"$SHARED_BIN_PATH\""));

    let clean = fs::read_to_string("scripts/start_clean_research.sh")
        .expect("clean research launcher should exist");
    assert!(clean.contains("if [[ -n \"${TRADING_SYSTEM_BIN_PATH:-}\" ]]"));
    assert!(clean.contains("复用上层已构建 trading_system"));
}

#[test]
fn runtime_launchers_own_ctrl_c_directly_without_a_signal_proxy() {
    let public_launchers = [
        "scripts/start_all_research.sh",
        "scripts/start_all_strategy_research.sh",
        "scripts/start_research_supervised.sh",
        "scripts/start_clean_research.sh",
        "scripts/start_services.sh",
    ];
    for path in public_launchers {
        let script = fs::read_to_string(path).expect("runtime launcher should exist");
        assert!(
            !script.contains("BTC_ALPHA_SIGNAL_PROXY_CHILD"),
            "{path} must receive Ctrl-C directly"
        );
        assert!(
            !script.contains("signal_proxy.py"),
            "{path} must not add a Python signal/session layer"
        );
    }
    assert!(
        !Path::new("scripts/lib/signal_proxy.py").exists(),
        "the retired signal proxy must be removed"
    );

    let services = fs::read_to_string("scripts/start_services.sh").unwrap();
    let request_strategy = services
        .find("request_process_stop \"$STRATEGY_PID\"")
        .expect("strategy stop must be requested");
    let request_liquidity = services
        .find("request_process_stop \"$LIQUIDITY_PID\"")
        .expect("liquidity stop must be requested");
    let shared_wait = services
        .find("wait_for_processes_stop")
        .expect("services must share one exit deadline");
    let reap_strategy = services
        .find("force_and_reap_process \"$STRATEGY_PID\"")
        .expect("strategy must be reaped");
    let reap_liquidity = services
        .find("force_and_reap_process \"$LIQUIDITY_PID\"")
        .expect("liquidity must be reaped");
    assert!(request_strategy < shared_wait);
    assert!(request_liquidity < shared_wait);
    assert!(shared_wait < reap_strategy);
    assert!(shared_wait < reap_liquidity);
    assert!(
        !services.contains("stop_process_tree \"$STRATEGY_PID\""),
        "normal service shutdown must not traverse an overlapping process tree"
    );

    let all_strategy = fs::read_to_string("scripts/start_all_strategy_research.sh").unwrap();
    assert!(all_strategy.contains("request_process_stop \"$SUPERVISOR_PID\""));
    assert!(all_strategy.contains("wait_for_processes_stop"));
    assert!(all_strategy.contains("force_and_reap_process \"$SUPERVISOR_PID\""));
}

#[test]
fn repeated_ctrl_c_forces_remaining_runtime_children_to_exit() {
    let helper = fs::read_to_string("scripts/lib/process_tree.sh")
        .expect("process cleanup helper should exist");
    assert!(helper.contains("arm_force_cleanup_on_second_signal()"));
    assert!(helper.contains("force_process_cleanup_now()"));
    assert!(helper.contains("stop_process_tree \"$pid\" 0"));

    for path in [
        "scripts/start_all_strategy_research.sh",
        "scripts/start_research_supervised.sh",
        "scripts/start_clean_research.sh",
        "scripts/start_services.sh",
    ] {
        let script = fs::read_to_string(path).expect("runtime launcher should exist");
        let begin = script
            .find("begin_process_cleanup")
            .expect("graceful cleanup should begin");
        let arm = script
            .find("arm_force_cleanup_on_second_signal")
            .expect("second signal should be armed");
        assert!(begin < arm, "{path} must arm force-exit during cleanup");
    }
}

#[test]
fn interruptible_sleep_wakes_a_trapped_shell_after_term() {
    let mut child = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/process_tree.sh; trap 'exit 143' TERM; interruptible_sleep 30",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("interruptible sleep probe should start");
    thread::sleep(Duration::from_millis(100));
    assert!(
        child.try_wait().expect("probe status").is_none(),
        "probe must still be waiting before TERM"
    );

    let signal_status = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("TERM command should run");
    assert!(signal_status.success());

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(status) = child.try_wait().expect("probe status after TERM") {
            assert_eq!(status.code(), Some(143));
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("trapped shell did not wake within two seconds");
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn runtime_long_waits_use_interruptible_sleep_and_cache_term_is_normal() {
    let watcher = fs::read_to_string("scripts/watch_microstructure_edge.sh")
        .expect("microstructure watcher should exist");
    assert!(watcher.contains("interruptible_sleep \"$sleep_for\""));

    let services =
        fs::read_to_string("scripts/start_services.sh").expect("service launcher should exist");
    assert!(services.contains("trap 'exit 0' INT TERM HUP"));
    assert!(services.contains("interruptible_sleep \"$CACHE_REFRESH_INTERVAL_SEC\""));

    let supervisor = fs::read_to_string("scripts/start_research_supervised.sh")
        .expect("research supervisor should exist");
    assert!(supervisor.contains("interruptible_sleep \"$backoff\""));
    assert!(
        !supervisor
            .lines()
            .any(|line| line.trim() == "sleep \"$backoff\"")
    );

    let all_strategy = fs::read_to_string("scripts/start_all_strategy_research.sh")
        .expect("all-strategy launcher should exist");
    assert!(all_strategy.contains("interruptible_sleep 5"));
    assert!(!all_strategy.lines().any(|line| line.trim() == "sleep 5"));
}

#[test]
fn runtime_launchers_allow_rust_drain_budget_at_every_owner_boundary() {
    let services = fs::read_to_string("scripts/start_services.sh").unwrap();
    assert!(services.contains("EXIT_GRACE_SEC=\"${EXIT_GRACE_SEC:-35}\""));

    let clean = fs::read_to_string("scripts/start_clean_research.sh").unwrap();
    assert!(clean.contains("SERVICE_EXIT_GRACE_SEC=\"${SERVICE_EXIT_GRACE_SEC:-35}\""));
    assert!(clean.contains("EXIT_GRACE_SEC=\"${EXIT_GRACE_SEC:-40}\""));
    assert!(clean.contains("EXIT_GRACE_SEC=\"$SERVICE_EXIT_GRACE_SEC\""));

    let supervisor = fs::read_to_string("scripts/start_research_supervised.sh").unwrap();
    assert!(supervisor.contains("CLEAN_EXIT_GRACE_SEC=\"${CLEAN_EXIT_GRACE_SEC:-40}\""));
    assert!(supervisor.contains("EXIT_GRACE_SEC=\"${EXIT_GRACE_SEC:-45}\""));
    assert!(supervisor.contains("EXIT_GRACE_SEC=\"$CLEAN_EXIT_GRACE_SEC\""));

    let all_strategy = fs::read_to_string("scripts/start_all_strategy_research.sh").unwrap();
    assert!(
        all_strategy.contains("SUPERVISOR_EXIT_GRACE_SEC=\"${SUPERVISOR_EXIT_GRACE_SEC:-45}\"")
    );
    assert!(all_strategy.contains("EXIT_GRACE_SEC=\"${EXIT_GRACE_SEC:-50}\""));
    assert!(all_strategy.contains("EXIT_GRACE_SEC=\"$SUPERVISOR_EXIT_GRACE_SEC\""));
}

#[test]
fn public_launchers_do_not_create_empty_argument_arrays() {
    let public_launchers = [
        "scripts/start_all_research.sh",
        "scripts/start_all_strategy_research.sh",
        "scripts/start_research_supervised.sh",
        "scripts/start_clean_research.sh",
        "scripts/start_services.sh",
    ];
    for path in public_launchers {
        let script = fs::read_to_string(path).expect("runtime launcher should exist");
        assert!(
            !script.contains("ORIGINAL_ARGS"),
            "{path} must not expand an empty Bash array under set -u"
        );
    }
}

#[test]
fn pure_all_research_launcher_starts_every_pipeline_without_archiving() {
    let path = "scripts/start_all_research.sh";
    let status = Command::new("bash")
        .args(["-n", path])
        .status()
        .expect("pure all-research launcher should parse");
    assert!(status.success());

    let script = fs::read_to_string(path).expect("pure all-research launcher should exist");
    for option in ["--config", "--bind", "--help"] {
        assert!(script.contains(option), "missing public option {option}");
    }
    assert!(script.contains("CONFIG_PATH=\"$CONFIG_PATH\" BIND_ADDR=\"$BIND_ADDR\""));
    assert!(script.contains("exec bash scripts/start_all_strategy_research.sh"));
    assert!(!script.contains("archive"));
    assert!(!script.contains("signal_proxy.py"));
    assert!(!script.contains("rm "));
    assert!(!script.contains("mv "));
    assert!(!script.contains(": >"));
    assert!(!std::path::Path::new("scripts/start_fresh_all_research.sh").exists());
}

#[test]
fn start_services_script_links_liquidity_service_to_strategy() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("liquidity-serve"));
    assert!(script.contains("--liquidity-snapshot-url"));
    assert!(script.contains("HEALTH_URL"));
    assert!(script.contains("trap 'cleanup 130' INT"));
    assert!(script.contains("request_process_stop"));
    assert!(script.contains("wait_for_processes_stop"));
    assert!(script.contains("force_and_reap_process"));
    assert!(script.contains("begin_process_cleanup"));
}

#[test]
fn path_structure_live_starts_shared_binance_rest_gateway_first() {
    let script = std::fs::read_to_string("scripts/start_ten_minute_path_structure_live.sh")
        .expect("path structure live launcher");
    let gateway = script
        .find("binance_rest_gateway_ensure")
        .expect("gateway readiness");
    let liquidity = script.find("liquidity-serve").expect("liquidity startup");
    assert!(gateway < liquidity);
    assert!(script.contains("BINANCE_REST_GATEWAY_URL=\"$GATEWAY_URL\""));
    assert!(script.contains("GATEWAY_OWNED"));
    assert!(script.contains("export TRADING_SESSION_ID="));
    assert!(script.contains("export TRADING_OBSERVABILITY_TERMINAL=0"));
    assert!(!script.contains("trace follow"));
    assert!(!script.contains("TRACE_FOLLOW_PID"));
}

#[test]
fn start_services_script_supervises_poly_sidecar_without_parent_duplication() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("POLYMARKET_PID=\"\""));
    assert!(script.contains("POLYMARKET_REQUIRED=0"));
    assert!(script.contains("polymarket_research_enabled"));
    assert!(script.contains("polymarket_assets_configured"));
    assert!(script.contains("${BTC_ALPHA_PARENT_SESSION:-0}"));
    assert!(script.contains("\"$BIN_PATH\" polymarket-probability --config \"$CONFIG_PATH\""));
    assert!(!script.contains("cargo run --quiet -- polymarket-probability"));
    assert!(script.contains("ui_self_check \"05\" \"POLY FEED\""));
    assert!(script.contains("is_running \"$POLYMARKET_PID\""));
    assert!(script.contains("request_process_stop \"$POLYMARKET_PID\""));
    assert!(script.contains("force_and_reap_process \"$POLYMARKET_PID\""));
    assert!(script.contains("if [[ \"$POLYMARKET_REQUIRED\" == \"1\" ]]"));
    assert!(script.contains("POLY_CHECK_RESULT=\"BYPASSED\""));
}

#[test]
fn polymarket_launcher_execs_the_owned_binary_without_a_cargo_process_layer() {
    let script = fs::read_to_string("scripts/start_polymarket_probability.sh")
        .expect("Polymarket launcher should exist");

    assert!(script.contains("cargo build"));
    assert!(script.contains("BIN_PATH="));
    assert!(script.contains("exec env RUST_LOG="));
    assert!(script.contains("\"$BIN_PATH\""));
    assert!(!script.contains("command=(cargo run"));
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
    let cleanup = fs::read_to_string("scripts/lib/project_process_cleanup.sh")
        .expect("project cleanup helper should exist");
    assert!(script.contains("source scripts/lib/project_process_cleanup.sh"));
    assert!(script.contains("lsof"));
    assert!(cleanup.contains("-d cwd"));
    assert!(cleanup.contains("target/release/trading_research"));
    assert!(cleanup.contains("target/debug/trading_research"));
    assert!(script.contains("trading_s"));
    assert!(script.contains("target/(debug|release)/trading_system"));
    assert!(script.contains("scripts/start_services.sh"));
    assert!(script.contains("polymarket-probability"));
    assert!(script.contains("POLYMARKET_PID"));
    assert!(script.contains("trap 'cleanup 130' INT"));
    assert!(script.contains("request_process_stop \"$SERVICE_PID\""));
    assert!(script.contains("wait_for_processes_stop"));
    assert!(script.contains("force_and_reap_process \"$SERVICE_PID\""));
    assert!(script.contains("begin_process_cleanup"));
    assert!(script.contains("research_join_enabled"));
    assert!(script.contains("asset_id"));
    assert!(script.contains("event_slug_prefix"));
    assert!(script.contains(r#"VERBOSE="${VERBOSE:-0}""#));
    assert!(script.contains(r"if ((${#EXTRA_ARGS[@]} > 0)); then"));
    assert!(script.contains(r#"service_args+=("${EXTRA_ARGS[@]}")"#));
}

#[test]
fn clean_research_launcher_detects_dash_prefixed_polymarket_auto_markets() {
    let script = fs::read_to_string("scripts/start_clean_research.sh")
        .expect("clean research launcher should exist");

    assert!(
        script.contains("^[[:space:]]+-?[[:space:]]*event_slug_prefix:[[:space:]]*[^[:space:]#]+"),
        "launcher must recognize YAML list entries such as '- event_slug_prefix:'"
    );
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
    assert!(script.contains("STARTUP_HEALTH_INTERVAL_SEC"));
    assert!(script.contains("if [[ \"$STATUS_STATE\" == \"running\" ]]"));
    assert!(script.contains("interruptible_sleep \"$health_sleep_sec\""));
    assert!(script.contains("health_ok"));
    assert!(script.contains("refresh_health_cache"));
    assert!(script.contains("SNAPSHOT_URL"));
    assert!(script.contains("current_liquidity_health.json"));
    assert!(script.contains("current_liquidity_snapshot.json"));
    assert!(script.contains("mv \"$health_tmp\" \"$HEALTH_CACHE\""));
    assert!(script.contains("health_cache_mtime_epoch"));
    assert!(script.contains("supervisor_status.json"));
    assert!(script.contains("trap 'cleanup 130' INT"));
    assert!(script.contains("request_process_stop \"$CHILD_PID\""));
    assert!(script.contains("wait_for_processes_stop"));
    assert!(script.contains("force_and_reap_process \"$CHILD_PID\""));
    assert!(script.contains("begin_process_cleanup"));
    assert!(script.contains("wait \"$CHILD_PID\""));
    assert!(script.contains("mv \"$status_tmp\" \"$STATUS_FILE\""));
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
    assert!(script.contains("ui_panel \"LIQUIDITY\""));
    assert!(script.contains("ui_panel \"STORAGE\""));
    assert!(script.contains("Paper "));
    assert!(script.contains("Alpha context "));
    assert!(script.contains("Markouts  $(ui_repo_path"));
    assert!(!script.contains("tail -n 5 \"$paper_csv\""));
}

#[test]
fn start_services_script_exposes_settlement_control_plane() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("print_settlement_control_plane"));
    assert!(script.contains("settlement_control_v1.sqlite3"));
    for lane in [
        "ten_minute_pricing",
        "poly_two_leg",
        "cross_market_probability",
        "alpha_context",
        "alpha_paper",
        "microstructure",
    ] {
        assert!(script.contains(lane), "missing settlement lane {lane}");
    }
    for field in [
        "journal_mode",
        "quick_check",
        "pending",
        "retry",
        "quarantined",
        "unacked",
    ] {
        assert!(
            script.contains(field),
            "missing settlement health field {field}"
        );
    }
    assert!(script.contains("settlement-trace --id"));
    assert!(script.contains("settlement-check"));
    assert!(script.contains("quick_check = \"deferred\""));
    assert!(!script.contains("connection.execute(\"pragma quick_check\")"));
    assert!(script.contains("settlement_results_unacknowledged"));
    assert!(script.contains("unacked = \"-\""));
    let index_probe = script
        .find("settlement_results_unacknowledged")
        .expect("startup health must probe the unacknowledged-result index");
    let unacked_count = script
        .find("select count(*) from settlement_results where acknowledged_at_ms is null")
        .expect("indexed startup health may count unacknowledged results");
    assert!(
        index_probe < unacked_count,
        "the index probe must guard the potentially expensive result count"
    );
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
fn ten_minute_m2_future_oos_launcher_is_prebuilt_explicit_and_fail_closed() {
    let path = "scripts/start_ten_minute_m2_future_oos.sh";
    let script = fs::read_to_string(path).expect("M2 future OOS launcher should exist");
    for required in [
        "target/release/trading_research",
        "ten_minute_pricing_markouts_v4.csv",
        "microstructure_state_samples_v4.csv",
        "ten_minute_reconstructed_pretrain_20260524_20260821_v2",
        "ten_minute_m2_future_oos_v3",
        "--candidate m2_z_only.v2",
        "--candidate m3_distance_shadow.v2",
        "ten-minute-m2 oos init",
        "ten-minute-m2 oos update",
        "ten-minute-m2 oos status",
        "--interval-sec",
        "--once",
        "scripts/lib/oos_supervisor.sh",
        "oos_supervisor_init",
        "STOP_REQUESTED",
    ] {
        assert!(
            script.contains(required),
            "missing launcher contract: {required}"
        );
    }
    assert!(script.contains("positive integer"));
    assert!(!script.contains("cargo build"));
    assert!(!script.contains("ten-minute-m2 train"));
    assert!(!script.contains("start_services.sh"));

    let status = Command::new("bash")
        .args(["-n", path])
        .status()
        .expect("bash syntax check should run");
    assert!(status.success());
}

#[test]
fn ten_minute_m2_shadow_launcher_is_prebuilt_research_only_and_interruptible() {
    let path = "scripts/start_ten_minute_m2_shadow.sh";
    let script = fs::read_to_string(path).expect("M2 live shadow launcher should exist");
    for required in [
        "target/release/trading_research",
        "ten_minute_pricing_samples_v4.csv",
        "ten_minute_m2_future_oos_v3",
        "m2_future_oos_state_v2.json",
        "m2_z_only.v2.json",
        "m3_distance_shadow.v2.json",
        "ten-minute-m2 shadow update",
        "M2_SHADOW_INTERVAL_SEC",
        "scripts/lib/oos_supervisor.sh",
        "oos_supervisor_init",
        "STOP_REQUESTED",
    ] {
        assert!(
            script.contains(required),
            "missing shadow contract: {required}"
        );
    }
    assert!(!script.contains("cargo build"));
    assert!(!script.contains("ten-minute-m2 train"));
    assert!(!script.contains(".worktrees"));
    let status = Command::new("bash")
        .args(["-n", path])
        .status()
        .expect("bash syntax check should run");
    assert!(status.success());
}

#[test]
fn all_strategy_research_supervises_m2_oos_and_live_shadow_children() {
    let script = fs::read_to_string("scripts/start_all_strategy_research.sh")
        .expect("all-strategy launcher should exist");
    for required in [
        "M2_FUTURE_PID",
        "M2_SHADOW_PID",
        "start_ten_minute_m2_future_oos.sh",
        "start_ten_minute_m2_shadow.sh",
        "start_m2_future_oos",
        "start_m2_shadow",
        "request_process_stop \"$M2_FUTURE_PID\"",
        "request_process_stop \"$M2_SHADOW_PID\"",
        "force_and_reap_process \"$M2_FUTURE_PID\"",
        "force_and_reap_process \"$M2_SHADOW_PID\"",
        "TRADING_SYSTEM_BIN_PATH=\"$SHARED_BIN_PATH\"",
    ] {
        assert!(
            script.contains(required),
            "missing M2 supervision: {required}"
        );
    }
    assert!(!script.contains(".worktrees"));
}

#[test]
fn worktree_launch_routes_runtime_and_m2_data_to_canonical_root() {
    let all_strategy = fs::read_to_string("scripts/start_all_strategy_research.sh")
        .expect("read all-strategy launcher");
    for required in [
        "TRADING_RUNTIME_ROOT",
        "M2_OOS_MARKOUTS",
        "M2_OOS_MICROSTRUCTURE",
        "M2_OOS_OUTPUT_DIR",
        "M2_SAMPLES_PATH",
        "M2_OUTPUT_DIR",
    ] {
        assert!(
            all_strategy.contains(required),
            "all-strategy launcher does not propagate {required}"
        );
    }
    let display = fs::read_to_string("scripts/start_ten_minute_pricing_display.sh")
        .expect("read ten-minute display");
    assert!(display.contains("TRADING_RUNTIME_ROOT"));
    assert!(display.contains("2-MODEL EVENT STREAM"));
    assert!(!display.contains("3-MODEL EVENT STREAM"));
    assert!(!display.contains("M2-Z+60s动量"));

    let runtime_main = fs::read_to_string("src/main.rs").expect("read runtime main");
    assert!(runtime_main.contains("TRADING_RUNTIME_ROOT"));
    assert!(runtime_main.contains("set_current_dir"));
}

#[test]
fn all_strategy_launcher_stops_restarting_permanently_disabled_m2_shadow() {
    let script = fs::read_to_string("scripts/start_all_strategy_research.sh")
        .expect("all-strategy launcher should exist");
    for required in [
        "M2_SHADOW_DISABLED=\"0\"",
        "if [[ \"$M2_SHADOW_DISABLED\" == \"0\" ]] && ! is_running \"$M2_SHADOW_PID\"; then",
        "if research_child_should_restart \"$m2_shadow_status\"; then",
        "M2_SHADOW_DISABLED=\"1\"",
        "M2_SHADOW_PID=\"\"",
        "M2/M3实时影子配置或运行所有权无效",
    ] {
        assert!(
            script.contains(required),
            "missing permanent M2 shadow supervision contract: {required}"
        );
    }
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
    assert!(script.contains("REPORT_WORKER_EXIT_GRACE_SEC"));
    assert!(
        script
            .contains("stop_process_tree \"$REPORT_WORKER_PID\" \"$REPORT_WORKER_EXIT_GRACE_SEC\"")
    );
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
    assert!(script.contains("microstructure-freeze-update"));
    assert!(script.contains("FREEZE_STATE_PATH="));
    assert!(script.contains("logs/frozen_microstructure_validation_v3.json"));
    assert!(script.contains("frozen_validation_v3_{timestamp}.json"));
    assert!(script.contains("FROZEN_OUTPUT_DIR="));
    assert!(script.contains("FROZEN_REPORT_BUDGET_BYTES="));
    assert!(script.contains("gzip -f \"$frozen_output_json\""));
    assert!(script.contains("prune_frozen_reports"));
    assert!(script.contains("if write_frozen_validation_report"));
    assert!(script.contains("poly-two-leg-report"));
    assert!(script.contains("write_poly_two_leg_report"));
    assert!(script.contains("cross-market-fusion-update"));
    assert!(script.contains("--dataset auto"));
    assert!(
        script.contains("[poly-two-leg][warn] report/storage failure; discovery watcher continues")
    );
    assert!(
        script.contains(
            "[freeze][warn] validation/report/storage failure; discovery watcher continues"
        )
    );
    assert!(!script.contains("--recent-hours"));
    assert!(!script.contains("--window-hours"));
}

#[test]
fn microstructure_edge_watcher_dry_run_loads_v3_freeze_paths_from_config() {
    let root = std::env::temp_dir().join(format!(
        "microstructure-edge-watcher-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let state_file = root.join("forward.state");
    let output = Command::new("bash")
        .args(["-x", "scripts/watch_microstructure_edge.sh"])
        .env("DRY_SCHEDULE", "1")
        .env("REQUIRE_HEALTH", "0")
        .env("SCHEDULE_SEED", "42")
        .env("STATE_FILE", &state_file)
        .env("OUTPUT_DIR", root.join("edge"))
        .env("FROZEN_OUTPUT_DIR", root.join("freeze"))
        .output()
        .expect("watcher dry schedule should run");

    assert!(
        output.status.success(),
        "watcher failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let trace = String::from_utf8_lossy(&output.stderr);
    assert!(trace.contains("FREEZE_STATE_PATH=logs/frozen_microstructure_validation_v3.json"));
    assert!(trace.contains(
        "artifacts/research_runs/frozen_validation/frozen_validation_v3_{timestamp}.json"
    ));
    assert!(state_file.exists());
    let schedule = fs::read_to_string(&state_file).expect("read watcher schedule state");
    let fields = schedule.trim().split(',').collect::<Vec<_>>();
    let offset_minutes = fields[2].parse::<u64>().expect("offset minutes");
    let window_start = fields[3].parse::<u64>().expect("window start");
    let window_end = fields[4].parse::<u64>().expect("window end");
    assert_eq!(offset_minutes % 10, 0);
    assert_eq!(window_start % 600, 0);
    assert_eq!(window_end % 600, 0);
    fs::remove_dir_all(root).expect("remove watcher dry-run files");
}

#[test]
fn microstructure_edge_watcher_updates_ten_minute_candidate_freeze_pipeline() {
    let script =
        std::fs::read_to_string("scripts/watch_microstructure_edge.sh").expect("watcher script");

    assert!(script.contains("ten-minute-candidate-update"));
    assert!(script.contains("ten_minute_candidate_mining"));
    assert!(script.contains("write_ten_minute_candidate_report"));
    assert!(script.contains("write_microstructure_edge_report"));
    assert!(script.contains("write_frozen_validation_report"));
    assert!(script.contains("write_poly_two_leg_report"));
    assert!(script.contains("report/storage failure; watcher continues"));
    assert!(script.contains("candidate mining/report/storage failure"));
    assert!(script.contains("ten_minute_pricing_markouts_v4.csv"));
    assert!(script.contains("ten_minute_candidate_validation_v6.json"));
    assert!(script.contains("ten_minute_candidates_v6_"));
    assert!(!script.contains("TEN_MINUTE_CANDIDATE_REPORT_PREFIX:-ten_minute_candidates_v3_"));

    let candidate_update = script
        .find("if [[ \"$TEN_MINUTE_CANDIDATE_ENABLED\"")
        .expect("ten-minute candidate update block");
    let asof_reversal = script
        .find("asof_output_json=\"${ASOF_REPORT_TEMPLATE")
        .expect("as-of reversal report block");
    assert!(
        candidate_update < asof_reversal,
        "ten-minute governance must run before the expensive as-of reversal report"
    );
}

#[test]
fn ten_minute_display_keeps_validation_research_details_out_of_primary_loop() {
    let script = std::fs::read_to_string("scripts/start_ten_minute_pricing_display.sh")
        .expect("read ten-minute display script");

    let primary_loop = script
        .split("while [[ \"$BACKEND_OWNED\" == \"0\" ]] || is_running \"$RESEARCH_PID\"; do")
        .nth(1)
        .expect("primary display loop");
    for verbose_field in [
        "validation_target = int(sys.argv[",
        "研究EV多=",
        "训练独立事件=",
        "研究公平多=",
        "latest_csv(",
    ] {
        assert!(
            !primary_loop.contains(verbose_field),
            "primary display still contains verbose field: {verbose_field}"
        );
    }
}

#[test]
fn ten_minute_display_renders_three_model_start_and_settlement_lifecycle() {
    let script = fs::read_to_string("scripts/start_ten_minute_pricing_display.sh")
        .expect("ten-minute display script should exist");
    for required in [
        "M2_OUTPUT_DIR",
        "ten_minute_m2_future_oos_v3",
        "m2_live_shadow_state_v1.json",
        "m2_future_oos_report_v2.json",
        "scripts/lib/ten_minute_m2_dashboard.py",
        "M2_LIVE_STATE_PATH",
        "M2_REPORT_PATH",
        "M2_DASHBOARD_RENDERER",
        "双模型实时研究看板",
        "RESEARCH ONLY",
        "python3 \"$M2_DASHBOARD_RENDERER\"",
        "display_signature",
        "--mode status",
        "--mode events",
        "SEEN_M2_EVENT_KEYS",
    ] {
        assert!(
            script.contains(required),
            "missing display contract: {required}"
        );
    }
    assert!(!script.contains(".worktrees"));
    let signature = script
        .split("file_signature()")
        .nth(1)
        .expect("file signature helper")
        .split("while is_running")
        .next()
        .expect("file signature body");
    assert!(signature.contains("$M2_LIVE_STATE_PATH"));
    assert!(signature.contains("$M2_REPORT_PATH"));
}

#[test]
fn ten_minute_display_seeds_then_announces_keyed_events_once() {
    let script = fs::read_to_string("scripts/start_ten_minute_pricing_display.sh")
        .expect("ten-minute display script should exist");

    for required in [
        "DISPLAY_HEARTBEAT_SEC=\"${DISPLAY_HEARTBEAT_SEC:-60}\"",
        "DISPLAY_INITIALIZED",
        "SEEN_M2_EVENT_KEYS",
        "event_key_seen",
        "remember_event_key",
        "current_prediction_line",
        "IFS=$'\\t' read -r event_key event_line",
    ] {
        assert!(
            script.contains(required),
            "missing compact event-display contract: {required}"
        );
    }
    assert!(script.contains("RESEARCH_LOG"));
    assert!(script.contains("RESEARCH ONLY"));
    assert!(!script.contains(".worktrees"));
}

#[test]
fn microstructure_edge_watcher_emits_realized_and_asof_reversal_reports() {
    let script =
        fs::read_to_string("scripts/watch_microstructure_edge.sh").expect("watcher script");
    assert!(script.contains("microstructure-asof-reversal"));
    assert!(script.contains("forward_asof_reversal_report_template"));
    assert!(script.contains("asof_reversal"));
}

#[test]
fn microstructure_edge_watcher_queues_finalization_without_blocking_next_window() {
    let script =
        fs::read_to_string("scripts/watch_microstructure_edge.sh").expect("watcher script");

    assert!(script.contains("REPORT_QUEUE_DIR="));
    assert!(script.contains("enqueue_report_job()"));
    assert!(script.contains("recover_orphaned_report_jobs()"));
    assert!(script.contains("start_report_worker()"));
    assert!(script.contains("claim_due_report_job()"));
    assert!(script.contains("watcher_cleanup()"));
    assert!(script.contains("trap watcher_cleanup EXIT"));
    assert!(script.contains("trap 'exit 130' INT"));
    assert!(script.contains("trap 'exit 143' TERM"));
    assert!(script.contains("failed $(basename \"$destination\"); scheduler continues"));

    let scheduler_loop = script
        .rsplit_once("while true; do")
        .map(|(_, loop_body)| loop_body)
        .expect("watcher scheduler loop");
    let finalization = scheduler_loop
        .split_once("wait_until \"$window_end_epoch\" \"collecting\"")
        .map(|(_, finalization)| finalization)
        .expect("window finalization segment");
    let enqueue = finalization
        .find("enqueue_report_job")
        .expect("completed window should be queued");
    let advance = finalization
        .find("advance_after_completed_window")
        .expect("scheduler should immediately advance");
    assert!(
        enqueue < advance,
        "the completed window must be persisted before the scheduler advances"
    );
    assert!(
        !finalization.contains("window_end_epoch + SETTLEMENT_DELAY_SEC"),
        "the scheduler must not wait for settlement before advancing"
    );
    assert!(
        !finalization.contains("run_report"),
        "report execution belongs to the background worker"
    );
}

#[test]
fn microstructure_edge_watcher_finalizes_alpha_from_the_settled_window_job() {
    let script =
        fs::read_to_string("scripts/watch_microstructure_edge.sh").expect("watcher script");
    let report_job = script
        .split_once("run_report_job()")
        .map(|(_, body)| body)
        .expect("shared finalized report job");
    let alpha_call = report_job
        .find("write_alpha_context_edge_report")
        .expect("settled report job must finalize Alpha");
    assert_eq!(
        report_job
            .matches("write_alpha_context_edge_report")
            .count(),
        1,
        "each settled window must finalize Alpha exactly once"
    );
    let asof_call = report_job
        .find("launch_asof_report_if_idle")
        .expect("existing as-of report remains in the shared job");
    assert!(
        alpha_call < asof_call,
        "Alpha must be finalized as core window work before optional as-of analysis"
    );
    for argument in [
        "--window-start-ms",
        "--window-end-ms",
        "--generation-id",
        "--finalized-at-ms",
        "--skip-empty-output",
    ] {
        assert!(
            script.contains(argument),
            "Alpha finalized window command is missing {argument}"
        );
    }

    let scheduler_loop = script
        .rsplit_once("while true; do")
        .map(|(_, body)| body)
        .expect("watcher scheduler loop");
    assert!(
        !scheduler_loop.contains("alpha-context-edge"),
        "the scheduler must never run Alpha analysis before the queued settlement job"
    );
}

#[test]
fn microstructure_edge_watcher_runs_asof_as_single_instance_background_work() {
    let script =
        fs::read_to_string("scripts/watch_microstructure_edge.sh").expect("watcher script");

    assert!(script.contains("ASOF_LOCK_DIR="));
    assert!(script.contains("launch_asof_report_if_idle()"));
    assert!(script.contains("asof_lock_is_live()"));
    assert!(script.contains("asof report already running; skipped"));
    assert!(script.contains("launch_asof_report_if_idle \"$asof_output_json\""));

    let report = script
        .split_once("run_report_job()")
        .map(|(_, report_body)| report_body)
        .expect("background report job function");
    let core_governance = report
        .find("write_ten_minute_candidate_report")
        .expect("ten-minute governance in core report job");
    let asof = report
        .find("launch_asof_report_if_idle")
        .expect("as-of background launch");
    assert!(
        core_governance < asof,
        "core ten-minute governance must be persisted before as-of starts"
    );
}

#[test]
fn microstructure_edge_watcher_persists_ops_report_failures_and_runs_daily_risk_reports() {
    let script =
        fs::read_to_string("scripts/watch_microstructure_edge.sh").expect("watcher script");

    assert!(script.contains("record_report_failure()"));
    assert!(script.contains("write_runtime_reports()"));
    assert!(script.contains("daily-report --config"));
    assert!(script.contains("risk-report --config"));
    assert!(script.contains("report_failures"));
}

#[test]
fn microstructure_edge_watcher_executes_reports_with_explicit_outputs_and_error_capture() {
    let script = fs::read_to_string("scripts/watch_microstructure_edge.sh").unwrap();
    assert!(!script.contains("cargo run"));
    assert!(
        script.find("  prepare_research_binary\n").unwrap()
            < script.find("\nload_or_initialize_state\n").unwrap()
    );
    let root = std::env::temp_dir().join(format!(
        "trading-system-runtime-reports-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let bin_dir = root.join("bin");
    let daily_dir = root.join("daily");
    let risk_dir = root.join("risk");
    let failure_dir = root.join("failures");
    let argv_log = root.join("argv.log");
    fs::create_dir_all(&bin_dir).expect("create fake bin directory");
    let fake_cargo = bin_dir.join("cargo");
    fs::write(
        &fake_cargo,
        r#"#!/usr/bin/env bash
printf '%s\n' "$*" >>"$FAKE_ARGV_LOG"
stage=""
output=""
previous=""
for arg in "$@"; do
  if [[ "$previous" == "--output" ]]; then output="$arg"; fi
  if [[ "$arg" == "daily-report" || "$arg" == "risk-report" ]]; then stage="$arg"; fi
  previous="$arg"
done
if [[ "$stage" == "${FAKE_FAIL_STAGE:-}" ]]; then
  printf 'injected %s stderr\n' "$stage" >&2
  exit 17
fi
if [[ -n "$output" ]]; then
  mkdir -p "$(dirname "$output")"
  printf '{"stage":"%s"}\n' "$stage" >"$output"
fi
"#,
    )
    .expect("write fake cargo");
    let mut permissions = fs::metadata(&fake_cargo).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&fake_cargo, permissions).unwrap();

    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = |fail_stage: &str| {
        Command::new("bash")
            .args([
                "-c",
                "export WATCHER_LIBRARY_ONLY=1; source scripts/watch_microstructure_edge.sh; write_runtime_reports",
            ])
            .env("PATH", &path)
            .env("NO_COLOR", "1")
            .env("FAKE_ARGV_LOG", &argv_log)
            .env("TRADING_RESEARCH_BIN_PATH", &fake_cargo)
            .env("FAKE_FAIL_STAGE", fail_stage)
            .env("DAILY_REPORT_DIR", &daily_dir)
            .env("RISK_REPORT_DIR", &risk_dir)
            .env("REPORT_FAILURE_DIR", &failure_dir)
            .output()
            .expect("runtime report helper should execute")
    };

    let failed = run("risk-report");
    assert!(!failed.status.success());
    let argv = fs::read_to_string(&argv_log).expect("read recorded report argv");
    assert!(argv.contains("daily-report --config config.yaml --output"));
    assert!(argv.contains("risk-report --config config.yaml --output"));
    assert!(fs::read_dir(&daily_dir).unwrap().next().is_some());
    let failure_path = failure_dir.join("0_0_risk-report.error");
    let failure = fs::read_to_string(&failure_path).expect("risk failure artifact");
    assert!(failure.contains("exit_status=17"));
    assert!(failure.contains("injected risk-report stderr"));

    let recovered = run("");
    assert!(recovered.status.success());
    assert!(
        !failure_path.exists(),
        "successful rerun clears stale failure"
    );
    assert!(fs::read_dir(&risk_dir).unwrap().next().is_some());

    let preflight = Command::new("bash")
        .args(["-c", "export WATCHER_LIBRARY_ONLY=1; source scripts/watch_microstructure_edge.sh; prepare_research_binary"])
        .env("TRADING_RESEARCH_BIN_PATH", &fake_cargo)
        .env("FAKE_ARGV_LOG", &argv_log)
        .env("FAKE_FAIL_STAGE", "disabled")
        .output().unwrap();
    assert!(preflight.status.success());
    assert!(fs::read_to_string(&argv_log).unwrap().contains("--help"));
    let missing = Command::new("bash")
        .args(["-c", "export WATCHER_LIBRARY_ONLY=1; source scripts/watch_microstructure_edge.sh; prepare_research_binary"])
        .env("TRADING_RESEARCH_BIN_PATH", root.join("missing-binary"))
        .output().unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("research binary is not executable"));

    fs::remove_dir_all(root).expect("remove runtime report fixture");
}

#[test]
fn microstructure_edge_watcher_keeps_legacy_failure_call_compatible() {
    let root = std::env::temp_dir().join(format!(
        "trading-system-legacy-report-failure-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new("bash")
        .args([
            "-c",
            "export WATCHER_LIBRARY_ONLY=1; source scripts/watch_microstructure_edge.sh; record_report_failure microstructure-edge report_or_storage_failure",
        ])
        .env("NO_COLOR", "1")
        .env("REPORT_FAILURE_DIR", &root)
        .output()
        .expect("legacy failure helper should execute");

    assert!(
        output.status.success(),
        "legacy failure helper broke: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let failure = fs::read_to_string(root.join("0_0_microstructure-edge.error"))
        .expect("legacy failure artifact");
    assert!(failure.contains("reason=report_or_storage_failure"));

    fs::remove_dir_all(root).expect("remove legacy report failure fixture");
}

#[test]
fn microstructure_edge_watcher_queue_helpers_are_restart_recoverable() {
    let root =
        std::env::temp_dir().join(format!("trading-system-edge-queue-{}", std::process::id()));
    let state_file = root.join("forward.state");
    let queue_dir = root.join("queue");
    fs::create_dir_all(&root).expect("create queue test directory");

    let output = Command::new("bash")
        .args([
            "-c",
            r#"
source scripts/watch_microstructure_edge.sh
schedule_seed=42
slot_start_epoch="$(date +%s)"
random_offset_minutes=0
window_start_epoch="$slot_start_epoch"
window_end_epoch="$slot_start_epoch"
SETTLEMENT_DELAY_SEC=0
enqueue_report_job
claimed="$(claim_due_report_job)"
test -f "$claimed"
recover_orphaned_report_jobs
test -f "${REPORT_QUEUE_QUEUED_DIR}/$(basename "$claimed")"

run_report_job() {
  return 0
}
REPORT_WORKER_POLL_SEC=1
start_report_worker
completed="${REPORT_QUEUE_COMPLETED_DIR}/$(basename "$claimed")"
for _ in 1 2 3 4 5; do
  test -f "$completed" && break
  sleep 1
done
test -f "$completed"
stop_local_report_worker
test ! -d "$REPORT_WORKER_LOCK_DIR"

slot_sec=2
window_sec=2
OFFSET_MAX_MINUTES=0
slot_start_epoch="$(( $(date +%s) - 2 ))"
completed_window_end="$((slot_start_epoch + 2))"
advance_after_completed_window "$completed_window_end"
test "$window_status" = "collecting"
printf 'queue-recovery=ok continuous-transition=ok\n'
"#,
        ])
        .env("WATCHER_LIBRARY_ONLY", "1")
        .env("DRY_SCHEDULE", "1")
        .env("REPORT_QUEUE_DIR", &queue_dir)
        .env("STATE_FILE", &state_file)
        .output()
        .expect("run watcher queue helper test");

    assert!(
        output.status.success(),
        "queue helper test failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("queue-recovery=ok"),
        "queue helper test did not complete"
    );
    fs::remove_dir_all(root).expect("remove queue test directory");
}

#[test]
fn all_strategy_research_starts_poly_two_leg_shadow_pipeline() {
    let script = fs::read_to_string("scripts/start_all_strategy_research.sh").unwrap();

    assert!(script.contains("POLY 2x5M + BINANCE 10M"));
    assert!(script.contains("POLY_TWO_LEG_REPORT_ENABLED=1"));
    assert!(script.contains("Markov path + independent Binance fair + Bayesian fusion"));
    assert!(script.contains("Research-only | manual promotion"));
    assert!(script.contains("start_micro_watcher"));
    assert!(script.contains("Discovery 主服务继续"));
    assert!(script.contains("盘口/融合报告 watcher 已重启"));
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
    assert!(!script.contains("--horizon-sec"));
    assert!(!script.contains("--payout-r"));
    assert!(script.contains("CLUSTER_GAP_SEC=\"${CLUSTER_GAP_SEC:-5}\""));
    assert!(script.contains("--cluster-gap-sec"));
    assert!(script.contains("RECENT_HOURS=\"${RECENT_HOURS:-6}\""));
    assert!(script.contains("MIN_SAMPLES=\"${MIN_SAMPLES:-10}\""));
    assert!(script.contains("--selected-only"));
    assert!(script.contains("--output-json"));
    assert!(script.contains("archive_superseded_report"));
    assert!(script.contains("alpha_strategy_test_"));
    assert!(script.contains("LIVE=\"${LIVE:-0}\""));
    assert!(script.contains("POLL_SEC=\"${POLL_SEC:-60}\""));
    assert!(script.contains("REPORT_INTERVAL_SEC=\"${REPORT_INTERVAL_SEC:-600}\""));
    assert!(script.contains("while true"));
}

#[test]
fn alpha_strategy_test_keeps_first_report_uncompressed() {
    let root = std::env::temp_dir().join(format!(
        "alpha-report-lifecycle-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let bin_dir = root.join("bin");
    let report_dir = root.join("reports");
    let csv_path = root.join("alpha_context_markouts_v4.csv");
    fs::create_dir_all(&bin_dir).expect("create fake binary directory");
    fs::create_dir_all(&report_dir).expect("create report directory");
    fs::write(&csv_path, "schema_version\n").expect("write isolated alpha csv fixture");

    let fake_cargo = bin_dir.join("cargo");
    fs::write(
        &fake_cargo,
        "#!/usr/bin/env bash\nset -euo pipefail\nwhile [[ $# -gt 0 ]]; do\n  if [[ \"$1\" == \"--output-json\" ]]; then\n    printf '{}' > \"$2\"\n    exit 0\n  fi\n  shift\ndone\nexit 2\n",
    )
    .expect("write fake cargo");
    let mut permissions = fs::metadata(&fake_cargo)
        .expect("fake cargo metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&fake_cargo, permissions).expect("make fake cargo executable");

    let inherited_path = std::env::var("PATH").expect("PATH is set");
    let output = Command::new("bash")
        .arg("scripts/test_alpha_strategies.sh")
        .env("CSV_PATH", &csv_path)
        .env(
            "REPORT_TEMPLATE",
            report_dir.join("alpha_strategy_test_{timestamp}.json"),
        )
        .env("PATH", format!("{}:{inherited_path}", bin_dir.display()))
        .output()
        .expect("run alpha report script with fake cargo");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let raw_reports = fs::read_dir(&report_dir)
        .expect("read report directory")
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "json")
        })
        .count();
    let compressed_reports = fs::read_dir(&report_dir)
        .expect("read report directory")
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "gz")
        })
        .count();
    assert_eq!(
        raw_reports, 1,
        "the first report must stay directly readable"
    );
    assert_eq!(
        compressed_reports, 0,
        "the first report must not be archived"
    );

    fs::remove_dir_all(root).expect("remove report lifecycle test directory");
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
    assert!(colored.contains("\u{1b}[38;5;65m 服务已就绪\u{1b}[0m"));
    assert!(colored.contains("服务已就绪"));
}

#[test]
fn terminal_ui_renders_service_panel_with_plain_text_fallback() {
    let output = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_panel LIQUIDITY ready '127.0.0.1:8787' 'price 62841.6 | latency 1070ms' 'depth warming | confidence High'",
        ])
        .output()
        .expect("service panel should run");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("service panel utf8");
    assert!(text.contains("+-- LIQUIDITY"));
    assert!(text.contains("[READY] 127.0.0.1:8787"));
    assert!(text.contains("price 62841.6 | latency 1070ms"));
    assert!(text.contains("depth warming | confidence High"));
    assert!(
        text.ends_with("+------------------------------------------------------------------+\n")
    );
    assert!(!text.contains('\u{1b}'));

    let colored = Command::new("bash")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; FORCE_COLOR=1 ui_panel LIQUIDITY ready '127.0.0.1:8787' 'price 62841.6'",
        ])
        .output()
        .expect("colored panel should run");
    assert!(colored.status.success());
    let colored = String::from_utf8(colored.stdout).expect("colored panel utf8");
    assert!(colored.contains("\u{1b}[38;5;65m 127.0.0.1:8787"));
}

#[test]
fn terminal_ui_renders_one_session_header_and_repository_relative_paths() {
    let output = Command::new("bash")
        .env("BTC_ALPHA_ROOT", "/Users/dongqing/trading_system")
        .args([
            "-c",
            "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_session_header 'RESEARCH SESSION' 'BTCUSDT PERPETUAL | dry-run | config.yaml'; ui_repo_path '/Users/dongqing/trading_system/logs/alpha_context_markouts_v4.csv'",
        ])
        .output()
        .expect("session header should run");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("session header utf8");
    assert_eq!(text.matches("FBCD").count(), 1);
    assert!(text.contains("EVENT HORIZON"));
    assert!(text.contains("RESEARCH SESSION"));
    assert!(text.contains("BTCUSDT PERPETUAL | dry-run | config.yaml"));
    assert!(text.ends_with("logs/alpha_context_markouts_v4.csv"));
    assert!(!text.contains("/Users/dongqing/trading_system/logs"));
}

#[test]
fn default_startup_uses_compact_data_and_record_summaries() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("ui_panel \"LIQUIDITY\""));
    assert!(script.contains("ui_panel \"STORAGE\""));
    assert!(!script.contains("[数据] 盘口="));
    assert!(!script.contains("[记录] 纸面="));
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
    assert!(plain.contains("FBCD"));
    assert!(plain.contains("EVENT HORIZON"));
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
fn ten_minute_display_does_not_recompute_model_or_trade_decisions() {
    let script = fs::read_to_string("scripts/start_ten_minute_pricing_display.sh")
        .expect("ten-minute display script should exist");

    assert!(script.contains("--mode events"));
    assert!(script.contains("--mode status"));
    for forbidden in [
        "break_even = 1.0 / 1.8",
        "markout_calibrated",
        "model_direction = \"NO_TRADE\"",
        "actionable_sample_minutes",
        "研究方向结果=",
    ] {
        assert!(
            !script.contains(forbidden),
            "display should not recompute decision field: {forbidden}"
        );
    }
}

#[test]
fn default_runtime_startup_hides_internal_sample_reference() {
    let app = fs::read_to_string("crates/trading-runtime/src/app/mod.rs")
        .expect("runtime App owner should exist");

    assert!(app.contains("[STRATEGY] LIVE {} · PAPER {} · RESEARCH {}"));
    assert!(!app.contains("策略模式：实时 Alpha"));
    assert!(!app.contains("启动历史种子"));
    assert!(!app.contains("样本参考："));
}

#[test]
fn ten_minute_m0_launcher_is_a_single_read_only_exec() {
    let script = fs::read_to_string("scripts/start_ten_minute_m0_probability.sh")
        .expect("M0 probability launcher should exist");

    assert!(script.contains("target/release/trading_system"));
    assert!(!script.contains("target/release/trading_research"));
    assert!(script.contains("ten-minute-m0-probability"));
    assert!(script.contains("--config"));
    assert!(script.contains("exec \"$BINARY\""));
    for forbidden in [
        "cargo build",
        "cargo run",
        "kill ",
        "pkill",
        "liquidity-serve",
        " start_services",
        " trading_system run",
        "restart",
        "sleep ",
    ] {
        assert!(
            !script.contains(forbidden),
            "read-only M0 launcher contains forbidden behavior: {forbidden}"
        );
    }
}
