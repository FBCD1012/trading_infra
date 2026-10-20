//! Component entrypoint: consumes a prestarted continuous-depth collector only.
use crate::{
    continuous_trade_gate::live::{LiveOos, PROTOCOL},
    fixed_joint_oos_panel::PanelRenderer,
};
use anyhow::{Result, ensure};
use clap::Parser;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer,
    init_process_observability_with_settings,
};

#[derive(Parser)]
#[command(
    about = "Real prospective state-gate OOS sidecar. Requires a RUNNING continuous-depth collector; never starts/stops shared market sources, fits, or trades."
)]
struct Args {
    #[arg(long)]
    model_dir: PathBuf,
    /// Existing continuous_depth directory (not the parent OOS directory).
    #[arg(long)]
    collection: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    /// Existing output directory of the canonical evidence sidecar. Missing
    /// records block only the evidence line and never alter model output.
    #[arg(long)]
    evidence_dir: Option<PathBuf>,
}
fn time(ms: Option<i64>) -> String {
    ms.and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| {
            t.with_timezone(&chrono::FixedOffset::east_opt(28800).unwrap())
                .format("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "--".into())
}
fn number(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map(|x| format!("{x:.digits$}"))
        .unwrap_or_else(|| "--".into())
}
fn percent(v: &Value) -> String {
    v.as_f64()
        .map(|x| format!("{:.1}%", 100. * x))
        .unwrap_or_else(|| "--".into())
}
fn short_time(ms: Option<i64>) -> String {
    ms.and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| {
            t.with_timezone(&chrono::FixedOffset::east_opt(28800).unwrap())
                .format("%H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "--".into())
}
fn remaining(target_ms: Option<i64>, now_ms: Option<i64>) -> String {
    target_ms
        .zip(now_ms)
        .map(|(target, now)| {
            let seconds = target.saturating_sub(now).max(0) / 1000;
            format!("{:02}:{:02}", seconds / 60, seconds % 60)
        })
        .unwrap_or_else(|| "--:--".into())
}
fn prediction_direction(value: &Value) -> &'static str {
    if value == "UP" { "多 ↑" } else { "空 ↓" }
}
fn actual_direction(up: bool) -> &'static str {
    if up { "涨 ↑" } else { "跌 ↓" }
}
fn evidence_reason(state: &Value) -> &'static str {
    match state["route"].as_str() {
        Some("CONTINUOUS_STATE_GATE")
            if state["weight"].as_f64().is_some_and(|weight| weight == 0.0) =>
        {
            "门控沿用原联合"
        }
        Some("CONTINUOUS_STATE_GATE") => "连续半径增强",
        Some("PRIOR_NO_QUALIFIED_DEPTH") => "半径不合格，沿用成交增强",
        Some("ORIGINAL_NO_CONTEXT") => "成交输入不足，沿用原联合",
        Some("CONTEXT_ONLY_GATE") => "成交增强",
        _ => "冻结联合结论",
    }
}

fn market_label(label: &str) -> &'static str {
    match label {
        "DIRECTIONAL_PRESSURE_WITH_RESPONSE" => "方向压力与价格响应",
        "PRESSURE_WITH_RESPONSE_DECAY" => "成交压力仍在但响应衰减",
        "OPPOSING_ABSORPTION_EVIDENCE" => "对手侧吸收证据",
        "LIQUIDITY_WITHDRAWAL" => "对手侧流动性撤退",
        "CONFLICTED_OR_DISORDERED" => "证据冲突或无序",
        "INSUFFICIENT_EVIDENCE" => "证据不足",
        _ => "未知规范状态",
    }
}

fn evidence_direction(value: &Value) -> &'static str {
    match value.as_str() {
        Some("Long") => "多 ↑",
        Some("Short") => "空 ↓",
        _ => "--",
    }
}

fn identity_prefix(value: &Value) -> String {
    value
        .as_str()
        .map(|identity| identity.chars().take(18).collect())
        .unwrap_or_else(|| "--".into())
}

pub fn render_lines(r: &Value) -> [String; 4] {
    let session = &r["session"];
    let p = &session["active_opportunity"];
    let o = &p["opportunity"];
    let selected = o["selected"] == true;
    let status = r["status"].as_str().unwrap_or("--");
    let conclusion = if selected {
        format!(
            "结论  开{} {}｜{}结算｜剩余 {}",
            prediction_direction(&o["direction"]),
            percent(&o["direction_probability"]),
            short_time(p["target_ms"].as_i64()),
            remaining(p["target_ms"].as_i64(), r["updated_at_ms"].as_i64())
        )
    } else if matches!(status, "STOPPED" | "FAILED") {
        format!(
            "状态  {status}｜{}",
            r["source_error"].as_str().unwrap_or("OOS已停止")
        )
    } else if let Some(error) = r["source_error"].as_str() {
        format!("判定  输入受限｜{error}")
    } else {
        format!(
            "判定  等待 {}｜当前无≥56%开仓结论",
            short_time(r["next_decision_ms"].as_i64())
        )
    };
    let model = if selected {
        format!(
            "依据  {}｜原联合{}｜成交专家{}｜权重{}｜半径{}bps",
            evidence_reason(&p["state"]),
            percent(&p["state"]["original"]),
            percent(&p["state"]["expert"]),
            percent(&p["state"]["weight"]),
            number(&p["radius_bps"], 2)
        )
    } else if matches!(status, "STOPPED" | "FAILED") {
        "依据  未产生新的开仓结论".into()
    } else if r["source_error"].is_string() {
        "原因  等待输入恢复；低于56%的结果不展示".into()
    } else {
        "原因  等待下一完整窗口；低于56%的结果不展示".into()
    };
    let s = &session["latest_settlement"];
    let count = |v: &Value| {
        v.as_u64()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "--".into())
    };
    let last = if s["opportunity"]["selected"] == true {
        if let Some(actual_up) = s["actual_up"].as_bool() {
            format!(
                "{} 预测{} → 实际{} {}",
                short_time(s["target_ms"].as_i64()),
                prediction_direction(&s["opportunity"]["direction"]),
                actual_direction(actual_up),
                if s["hit"] == true { "✓" } else { "✗" }
            )
        } else {
            format!(
                "{} 结算{}",
                short_time(s["target_ms"].as_i64()),
                s["status"].as_str().unwrap_or("不可用")
            )
        }
    } else {
        "暂无本次合格结算".into()
    };
    let canonical = &r["canonical_evidence"];
    let evidence = if selected {
        match canonical["status"].as_str() {
            Some("READY") if canonical["state"]["label"] == "INSUFFICIENT_EVIDENCE" => {
                let reason = match canonical["rejections"]["regime"].as_str() {
                    Some("INSUFFICIENT_20M_HISTORY") => "20分钟历史不足",
                    Some(reason) => reason,
                    None => "规范证据不足",
                };
                format!(
                    "证据  {reason}｜ID {}｜上次 {last}",
                    identity_prefix(&canonical["evidence_identity_sha256"])
                )
            }
            Some("READY") => format!(
                "证据  {}｜证据方向 {}｜ID {}｜上次 {last}",
                market_label(canonical["state"]["label"].as_str().unwrap_or("")),
                evidence_direction(&canonical["state"]["direction"]),
                identity_prefix(&canonical["evidence_identity_sha256"])
            ),
            Some("BLOCKED") => "证据  规范证据未持久化｜不改变模型概率｜上次 ".to_owned() + &last,
            _ => format!("证据  当前无兼容规范状态｜不改变模型概率｜上次 {last}"),
        }
    } else {
        format!("证据  当前无合格开仓结论｜上次 {last}")
    };
    let collection_state = if matches!(status, "STOPPED" | "FAILED") {
        if status == "STOPPED" {
            "OOS已停止"
        } else {
            "OOS异常"
        }
    } else if r["source_error"].is_string() || r["collection"]["status"] == "SOURCE_BLOCKED" {
        "采集受限"
    } else {
        "持续采集中"
    };
    [
        conclusion,
        model,
        evidence,
        format!(
            "样本  本次有效{}｜待结算{}｜{collection_state}",
            count(&session["selected_scored"]),
            count(&session["selected_pending"])
        ),
    ]
}

#[derive(Default)]
struct NonTtyPublication {
    last_active: Option<Value>,
}
impl NonTtyPublication {
    fn should_emit(&mut self, report: &Value, event: bool, health_changed: bool) -> bool {
        let active = &report["session"]["active_opportunity"];
        let emit = event || health_changed || self.last_active.as_ref() != Some(active);
        self.last_active = Some(active.clone());
        emit
    }
}

fn final_frame(
    panel: &mut PanelRenderer,
    report: &Result<Value>,
    status: &str,
    tty: bool,
) -> String {
    let fallback = serde_json::json!({"status":status,"source_error":"FINAL_REPORT_WRITE_FAILED"});
    let rows = render_lines(report.as_ref().unwrap_or(&fallback));
    if tty {
        let mut output = panel.render(&rows);
        output.push_str(&panel.finish());
        output
    } else {
        format!("{}\n", rows.join("\n"))
    }
}

pub fn run() -> Result<()> {
    let args = Args::parse();
    let stop = Arc::new(AtomicBool::new(false));
    let mut signals = vec![];
    for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signals.push(signal_hook::flag::register(sig, stop.clone())?);
    }
    let guard = init_process_observability_with_settings("continuous-state-future-oos", |s| {
        s.terminal_enabled = false
    })?;
    let module = guard.module(ModuleDescriptor::new(
        "continuous-state-future-oos",
        ObservabilityLayer::Research,
        PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    module.started();
    let clock = || chrono::Utc::now().timestamp_millis();
    let binary = format!(
        "{:x}",
        Sha256::digest(std::fs::read(std::env::current_exe()?)?)
    );
    let mut live = LiveOos::open_with_evidence(
        &args.model_dir,
        &args.collection,
        &args.output_dir,
        args.evidence_dir.as_deref(),
        &binary,
        clock,
    )?;
    println!(
        "[启动] 成交＋连续半径状态门控 · 仅展示方向概率≥56% · 全量持续采集 · 仅研究 · NO TRADE"
    );
    println!(
        "[窗口] 从下一完整T0开始｜{} 判定｜目标T0+10分钟，不是入场后10分钟",
        time(Some(live.next + 181000))
    );
    let tty = io::stdout().is_terminal();
    let mut panel = PanelRenderer::default();
    let mut publication = NonTtyPublication::default();
    let mut last_report = 0;
    let mut last_error = None;
    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            let events = live.poll(clock)?;
            let now = clock();
            let changed = last_error != live.source_error;
            if now - last_report >= 5000 || !events.is_empty() || changed {
                let r = live.report(
                    now,
                    if live.source_error.is_none() {
                        "RUNNING"
                    } else {
                        "SOURCE_BLOCKED"
                    },
                )?;
                if changed || last_report == 0 {
                    module.health(
                        if live.source_error.is_none() {
                            HealthState::Healthy
                        } else {
                            HealthState::Degraded
                        },
                        live.source_error.as_deref().unwrap_or(
                            "Source reports fresh; awaiting or tracking prospective OOS, no trade",
                        ),
                    );
                }
                if tty {
                    print!("{}", panel.render(&render_lines(&r)));
                    io::stdout().flush()?;
                } else if publication.should_emit(&r, !events.is_empty(), changed) {
                    // Same projection as TTY: no filtered/old direction leaks in event logs.
                    println!("{}", render_lines(&r).join("\n"));
                }
                last_report = now;
                last_error = live.source_error.clone();
            }
            ensure!(
                live.unhealthy_since.is_none_or(|t| now - t < 60000),
                "STATE_OOS_UPSTREAM_UNAVAILABLE_60S:{}",
                live.source_error.as_deref().unwrap_or("unknown")
            );
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    })();
    let status = if result.is_ok() { "STOPPED" } else { "FAILED" };
    let final_report = live.report(clock(), status);
    print!("{}", final_frame(&mut panel, &final_report, status, tty));
    io::stdout().flush()?;
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "OOS stopped; shared collector untouched; all writes synchronous",
        ),
        Err(e) => module.health(HealthState::Unavailable, format!("{e:#}")),
    };
    module.stopped();
    for id in signals {
        signal_hook::low_level::unregister(id);
    }
    result?;
    final_report?;
    println!("[停止] OOS记录已保存；原行情采集未停止");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn non_tty_publishes_expiry_once_without_a_settlement_event() {
        let mut publication = NonTtyPublication::default();
        let mut report = json!({"session":{"active_opportunity":{
            "window_start_ms":600000,"target_ms":1200000,
            "opportunity":{"selected":true,"direction":"UP","direction_probability":0.56}}}});
        assert!(publication.should_emit(&report, false, false));
        assert!(!publication.should_emit(&report, false, false));
        report["session"]["active_opportunity"] = Value::Null;
        assert!(
            publication.should_emit(&report, false, false),
            "expiry must clear the last opportunity"
        );
        assert!(
            !publication.should_emit(&report, false, false),
            "unchanged heartbeat must stay quiet"
        );
        assert!(publication.should_emit(&report, true, false));
        assert!(publication.should_emit(&report, false, true));
    }
    #[test]
    fn shutdown_repaints_before_finish_even_when_report_persistence_fails() {
        let mut panel = PanelRenderer::default();
        let active = json!({"session":{"active_opportunity":{
            "opportunity":{"selected":true,"direction":"UP","direction_probability":0.7}}}});
        assert!(panel.render(&render_lines(&active)).contains("开多"));
        let stopped = Ok(json!({"status":"STOPPED","session":{"active_opportunity":null}}));
        let output = final_frame(&mut panel, &stopped, "STOPPED", true);
        assert!(output.starts_with("\r\x1b[3A"));
        assert!(output.contains("STOPPED") && !output.contains("做多") && !output.contains("做空"));
        assert!(output.ends_with("\x1b[?7h\n"));
        assert_eq!(panel.finish(), "");
        panel.render(&render_lines(&active));
        let failed = Err(anyhow::anyhow!("disk write failed"));
        let output = final_frame(&mut panel, &failed, "FAILED", true);
        assert!(output.starts_with("\r\x1b[3A"));
        assert!(output.contains("FAILED") && output.contains("FINAL_REPORT_WRITE_FAILED"));
        assert!(!output.contains("做多") && !output.contains("做空"));
        let output = final_frame(&mut panel, &stopped, "STOPPED", false);
        assert!(output.contains("STOPPED") && !output.contains('\x1b'));
    }
    #[test]
    fn compact_cli_only_shows_current_selected_opportunity_and_no_old_comparisons() {
        let mut r = json!({"status":"RUNNING","updated_at_ms":1200000,"next_decision_ms":1800000,
            "latest_prediction":{"state":{"probability":0.99}},
            "session":{"predictions":2,"scored":1,"filtered":1,"selected_predictions":1,
                "active_opportunity":null,"latest_settlement":null,"selected_pending":0,
                "selected_scored":1},
            "collection":{"status":"COLLECTING","trade":{"added":3,"pending":1},
                "continuous":{"added":2,"pending":1},"process":{"added":1,"pending":0}}});
        let rows = render_lines(&r);
        let text = rows.join("\n");
        assert_eq!(rows.len(), 4);
        assert!(!text.contains("上涨") && !text.contains("下跌"), "{text}");
        assert!(!text.contains("观望") && !text.contains("旧候选"), "{text}");
        assert!(text.contains("判定  等待 08:30"), "{text}");
        assert!(
            text.contains("样本  本次有效1｜待结算0｜持续采集中"),
            "{text}"
        );
        assert!(!text.contains("LogLoss") && !text.contains("AUC"), "{text}");
        r["session"]["active_opportunity"] = json!({"target_ms":1800000,"radius_bps":4.6,
            "state":{"weight":0.531,"route":"CONTINUOUS_STATE_GATE","original":0.584,
                "expert":0.642,"probability":0.617},
            "opportunity":{"selected":true,"direction":"UP","direction_probability":0.56}});
        let text = render_lines(&r).join("\n");
        assert!(
            text.contains("结论  开多 ↑ 56.0%｜08:30结算｜剩余 10:00"),
            "{text}"
        );
        assert!(
            text.contains("依据  连续半径增强｜原联合58.4%｜成交专家64.2%｜权重53.1%｜半径4.60bps"),
            "{text}"
        );
        assert!(!text.contains("观望") && !text.contains("旧候选"), "{text}");
    }

    #[test]
    fn compact_cli_surfaces_source_limit_without_leaking_a_direction() {
        let r = json!({"status":"SOURCE_BLOCKED","source_error":"STATE_OOS_SOURCE_REPORT_STALE",
            "next_decision_ms":1800000,"session":{"active_opportunity":null,
                "latest_settlement":null,"selected_scored":0,"selected_pending":0},
            "collection":{"status":"SOURCE_BLOCKED"}});
        let text = render_lines(&r).join("\n");
        assert!(
            text.contains("判定  输入受限｜STATE_OOS_SOURCE_REPORT_STALE"),
            "{text}"
        );
        assert!(
            text.contains("样本  本次有效0｜待结算0｜采集受限"),
            "{text}"
        );
        assert!(
            !text.contains("开多") && !text.contains("开空") && !text.contains("观望"),
            "{text}"
        );
    }
    #[test]
    fn compact_cli_settlement_uses_frozen_selected_decision_not_next_prediction() {
        let r = json!({"status":"RUNNING","session":{"active_opportunity":{
            "target_ms":2400000,"opportunity":{"selected":true,"direction":"UP","direction_probability":0.61}},
            "latest_settlement":{"target_ms":1800000,"status":"VALID","actual_up":false,"hit":true,
                "opportunity":{"selected":true,"direction":"DOWN","direction_probability":0.56}}}});
        let text = render_lines(&r).join("\n");
        assert!(
            text.contains("开多") && text.contains("预测空 ↓ → 实际跌 ↓ ✓"),
            "{text}"
        );
        assert!(!text.contains("旧"), "{text}");
    }
    #[test]
    fn settlement_display_binds_to_its_own_prediction_not_latest_window() {
        let r = json!({"session":{"active_opportunity":{"window_start_ms":1200000,"target_ms":1800000,
            "opportunity":{"selected":true,"direction":"UP","direction_probability":0.8}},
            "latest_settlement":{"target_ms":1200000,"status":"VALID","actual_up":false,"hit":true,
            "opportunity":{"selected":true,"direction":"DOWN","direction_probability":0.7}}}});
        let l = render_lines(&r);
        assert!(l[0].contains("开多"));
        assert!(l[2].contains("08:20"));
        assert!(l[2].contains("预测空 ↓ → 实际跌 ↓ ✓"));
        assert!(!l.join("\n").contains("旧"));
        let mut settled = r;
        settled["session"]["active_opportunity"] = Value::Null;
        let text = render_lines(&settled).join("\n");
        assert!(text.contains("判定  等待") && !text.contains("开多") && !text.contains("开空"));
    }
}
