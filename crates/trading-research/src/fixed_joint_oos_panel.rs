//! Five-row terminal projection. Never used by inference, admission or scoring.
use crate::fixed_joint_oos::{Prediction, Settlement};
use serde_json::Value;

pub struct PanelSnapshot<'a> {
    pub predictions: &'a [Prediction],
    pub settlements: &'a [Settlement],
    pub candidates: Option<&'a [Value]>,
    pub report: &'a Value,
    pub progress: &'a Value,
    pub status: &'a str,
    pub now: i64,
    pub pulse: &'a str,
}
pub fn panel_lines(v: &PanelSnapshot<'_>) -> [String; 5] {
    let pending = crate::fixed_joint_oos_display::pending_prediction(v.predictions, v.settlements);
    let paired = v.candidates.is_some();
    let candidate = |p: &Prediction| {
        crate::joint_microstructure_rebuild::live_wall_display::matched_candidate(
            p,
            v.candidates
                .and_then(|rows| rows.iter().find(|r| r["event_id"] == p.event_id)),
        )
    };
    let (prediction, reason) = if let Some(p) = pending {
        let row = candidate(p);
        let (label, _, probability) = forecast(p, row, paired);
        (
            format!(
                "预测  {label}{}｜{}结算",
                probability
                    .map(|p| format!(" {:.1}%", p * 100.))
                    .unwrap_or_default(),
                short_time(Some(p.target_settlement_ms))
            ),
            format!("原因  {}", model_reason(p, row, paired)),
        )
    } else {
        let due = v.progress["prediction_due_ms"].as_i64();
        (
            format!(
                "预测  等待{}",
                due.map(|t| format!(" {} 判定", short_time(Some(t))))
                    .unwrap_or_else(|| "完整窗口".into())
            ),
            format!(
                "原因  {}",
                if v.status.starts_with("DEGRADED:") {
                    input_reason(v.status)
                } else if v.status == "WARMING_UP" {
                    "正在预热，尚未形成预测"
                } else {
                    "等待M2/M3与路径证据，不提前给概率"
                }
            ),
        )
    };
    let last = v
        .settlements
        .last()
        .map(|s| {
            let p = v.predictions.iter().find(|p| {
                p.event_id == s.event_id && p.target_settlement_ms == s.target_settlement_ms
            });
            let predicted = p
                .map(|p| forecast(p, candidate(p), paired).1)
                .unwrap_or("?");
            let actual = if s.unavailable_reason.is_some()
                || s.price.is_none_or(|p| !p.is_finite() || p <= 0.)
            {
                "?"
            } else {
                match (s.settled_up, s.flat) {
                    (Some(true), false) => "↑",
                    (Some(false), false) => "↓",
                    (None, true) => "=",
                    _ => "?",
                }
            };
            let outcome = if actual == "?" || predicted == "?" {
                "不可评估"
            } else if actual == "=" {
                "平价·不评分"
            } else if predicted == "—" || predicted == "=" {
                "无涨跌判定"
            } else if predicted == actual {
                "✓"
            } else {
                "✗"
            };
            format!(
                "{} {predicted}→{actual} {outcome}",
                short_time(Some(s.target_settlement_ms))
            )
        })
        .unwrap_or_else(|| "暂无结算".into());
    let scored = if paired { "scored" } else { "scored_windows" };
    let count = |key: &str| {
        v.report[key]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "--".into())
    };
    let metrics = if paired {
        &v.report["final"]
    } else {
        &v.report["metrics"]["interactive_path"]
    };
    let metric = |key: &str, max: f64| {
        if v.report[scored].as_u64().is_some_and(|n| n > 0) {
            metrics[key]
                .as_f64()
                .filter(|x| x.is_finite() && *x >= 0. && *x <= max)
                .map(|n| format!("{n:.4}"))
                .unwrap_or_else(|| "--".into())
        } else {
            "--".into()
        }
    };
    let health = if v.status == "STOPPED" {
        "已停止"
    } else if v.status == "WARMING_UP" {
        "预热中"
    } else if v.progress["input_healthy"] == true {
        "输入合格"
    } else {
        "输入受限"
    };
    let (due, stage) = if let Some(p) = pending {
        (Some(p.target_settlement_ms), "结算")
    } else if let Some(t) = v.progress["prediction_due_ms"].as_i64() {
        (Some(t), "判定")
    } else {
        (v.progress["next_attempt_ms"].as_i64(), "窗口")
    };
    let remaining = due
        .map(|t| {
            let sec = (t.saturating_sub(v.now).max(0) + 999) / 1000;
            format!("{stage} {:02}:{:02}", sec / 60, sec % 60)
        })
        .unwrap_or_else(|| "等待输入".into());
    let age = v.progress["last_trade_age_ms"]
        .as_i64()
        .filter(|t| *t >= 0)
        .map(|t| format!("｜上笔{:.1}s", t as f64 / 1000.))
        .unwrap_or_default();
    let evaluation = if v.report["schema_version"] == crate::available_trade_live::OOS_SCHEMA {
        let pair = |key: &str, max: f64| {
            let base = v.report["original"][key]
                .as_f64()
                .filter(|x| {
                    v.report[scored].as_u64().is_some_and(|n| n > 0)
                        && x.is_finite()
                        && *x >= 0.
                        && *x <= max
                })
                .map(|x| format!("{x:.4}"))
                .unwrap_or_else(|| "--".into());
            format!("{base}→{}", metric(key, max))
        };
        format!(
            "评估  原→新 LogLoss {}｜AUC {}｜Brier {}",
            pair("log_loss", f64::MAX),
            pair("up_auc", 1.),
            pair("up_brier", 1.)
        )
    } else {
        format!(
            "评估  LogLoss {}｜AUC {}｜Brier {}",
            metric("log_loss", f64::MAX),
            metric(if paired { "up_auc" } else { "auc" }, 1.),
            metric(if paired { "up_brier" } else { "brier" }, 1.)
        )
    };
    [
        prediction,
        reason,
        format!(
            "上次  {last}｜有效{}｜待结算{}",
            count(scored),
            count("pending")
        ),
        evaluation,
        format!("状态  {} {health}｜{remaining}{age}｜仅供研究", v.pulse),
    ]
}

fn short_time(ms: Option<i64>) -> String {
    ms.and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "--".into())
}
fn forecast(
    p: &Prediction,
    row: Option<&Value>,
    paired: bool,
) -> (&'static str, &'static str, Option<f64>) {
    if paired {
        let Some(r) = row else {
            return ("不可用", "?", None);
        };
        let (label, arrow, index) = match r["decision"]["direction"].as_str() {
            Some("UP") => ("上涨 ↑", "↑", 0),
            Some("DOWN") => ("下跌 ↓", "↓", 1),
            Some("FLAT") => ("平价", "=", 2),
            Some("NEUTRAL") => ("无倾向", "—", 0),
            _ => return ("不可用", "?", None),
        };
        let probability = r["final"][index]
            .as_f64()
            .filter(|p| p.is_finite() && (0.0..=1.).contains(p));
        if probability.is_none() {
            ("不可用", "?", None)
        } else {
            (label, arrow, probability)
        }
    } else {
        let up = p.interactive_probability;
        if !up.is_finite() || !(0.0..=1.).contains(&up) {
            ("不可用", "?", None)
        } else if up > 0.5 {
            ("上涨 ↑", "↑", Some(up))
        } else if up < 0.5 {
            ("下跌 ↓", "↓", Some(1. - up))
        } else {
            ("无倾向", "—", Some(up))
        }
    }
}
fn model_reason(p: &Prediction, row: Option<&Value>, paired: bool) -> String {
    if !paired {
        return "M2/M3＋路径联合判断".into();
    }
    let Some(r) = row else {
        return "候选未发布或未配对；最终预测不可用".into();
    };
    match r["route"].as_str() {
        Some("DYNAMIC_TRADE_ENHANCEMENT") => {
            let pct = |v: &Value| {
                v.as_f64()
                    .filter(|x| x.is_finite() && (0.0..=1.).contains(x))
                    .map(|x| format!("{:.1}%", x * 100.))
                    .unwrap_or_else(|| "--".into())
            };
            format!(
                "成交增强｜原看涨{}→{}｜专家{}｜权重{}",
                pct(&r["original"][0]),
                pct(&r["final"][0]),
                pct(&r["expert_probability"]),
                pct(&r["dynamic_weight"])
            )
        }
        Some("DYNAMIC_TRADE_RANGE_ENHANCEMENT" | "V3_WALL_ENHANCEMENT" | "ACTIVE_WALL_EXPERT") => {
            let label = if r["route"] == "DYNAMIC_TRADE_RANGE_ENHANCEMENT" {
                "成交＋范围深度增强"
            } else {
                "盘口墙增强"
            };
            let final_up = r["final"][0]
                .as_f64()
                .filter(|p| p.is_finite() && (0.0..=1.).contains(p));
            final_up
                .map(|up| {
                    format!(
                        "{label}｜看涨{:.1}%→{:.1}%",
                        p.interactive_probability * 100.,
                        up * 100.
                    )
                })
                .unwrap_or_else(|| "增强输出不可用".into())
        }
        Some("ORIGINAL_DYNAMIC_GATE_ZERO") => "增强权重为零｜沿用原联合".into(),
        Some("ORIGINAL_RANGE_INPUT_UNAVAILABLE") => range_fallback_reason(r),
        Some("ORIGINAL_TRADE_INPUT_UNAVAILABLE") => "成交增强输入不足｜沿用原联合".into(),
        Some("ORIGINAL_NO_ELIGIBLE_WALL") => "无合格墙｜沿用原联合".into(),
        Some("ORIGINAL_EXPERT_INPUT_UNAVAILABLE") => "墙输入不可用｜沿用原联合".into(),
        _ => "模型依据不可用，详见Trace".into(),
    }
}
fn range_fallback_reason(row: &Value) -> String {
    let primary = row["input_rejection"].as_str().unwrap_or("");
    let mut parts = vec![range_reason(primary).to_string()];
    let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
    for d in crate::live_range_depth::recorded_phase_diagnostics(row) {
        let Some(reason) = d.rejection.filter(|reason| reason != primary) else {
            continue;
        };
        if let Some((_, phases)) = groups.iter_mut().find(|(code, _)| *code == reason) {
            phases.push(d.phase);
        } else {
            groups.push((reason, vec![d.phase]));
        }
    }
    for (reason, phases) in groups {
        parts.push(format!("{}{}", phases.join("/"), range_reason(&reason)));
    }
    parts.push("沿用原联合".into());
    parts.join("｜")
}
fn range_reason(reason: &str) -> &'static str {
    if reason == "RANGE_SOURCE_IDENTITY_MISSING" {
        "行情源缺少身份，需升级"
    } else if reason.contains("PARTIAL") {
        "深度不完整"
    } else if reason.contains("STALE") {
        "深度已过期"
    } else if reason.contains("POLL") {
        "盘口读取中断"
    } else if reason.contains("SOURCE") {
        "盘口来源不一致"
    } else if reason.contains("SEQUENCE") {
        "盘口序列不连续"
    } else if reason == "RANGE_DEPTH_CLOCK" {
        "时钟不一致"
    } else if reason == "RANGE_DEPTH_UNAVAILABLE" {
        "深度字段缺失"
    } else if reason == "RANGE_DEPTH_MISSING_PHASE" {
        "阶段未收到"
    } else if reason == "RANGE_PHASE_AUDIT_INVALID" {
        "阶段记录异常"
    } else {
        "深度证据不足"
    }
}
fn input_reason(reason: &str) -> &'static str {
    if reason.contains("T0_LATE_OR_NOT_PROSPECTIVE") {
        "等待下一完整窗口"
    } else if reason.contains("TRADE_STALE") {
        "成交输入过期，等待恢复"
    } else if reason.contains("LATE_TRADE") {
        "成交迟到，本窗口不补预测"
    } else if reason.contains("SOURCE") || reason.contains("DISCONNECT") {
        "行情源不可用，等待恢复"
    } else {
        "输入受限，等待下一完整窗口"
    }
}

#[derive(Default)]
pub struct PanelRenderer {
    painted: bool,
}
impl PanelRenderer {
    pub fn render(&mut self, rows: &[String]) -> String {
        let mut out = if self.painted {
            format!("\r\x1b[{}A", rows.len().saturating_sub(1))
        } else {
            String::new()
        };
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                out.push('\n')
            }
            out.push_str("\r\x1b[2K\x1b[?7l");
            out.extend(row.chars().map(|c| if c.is_control() { ' ' } else { c }));
            out.push_str("\x1b[?7h");
        }
        self.painted = true;
        out
    }
    pub fn finish(&mut self) -> String {
        if std::mem::take(&mut self.painted) {
            "\x1b[?7h\n".into()
        } else {
            String::new()
        }
    }
}
#[derive(Default)]
pub struct MarketPulse {
    last: Option<u64>,
    frame: usize,
}
impl MarketPulse {
    pub fn observe(&mut self, trade_id: Option<u64>) {
        if let Some(id) = trade_id {
            if self.last.is_some_and(|old| id > old) {
                self.frame = (self.frame + 1) % 4;
            }
            self.last = Some(self.last.map_or(id, |old| old.max(id)));
        }
    }
    pub fn glyph(&self) -> &'static str {
        if self.last.is_none() {
            "·"
        } else {
            ["⠋", "⠙", "⠹", "⠸"][self.frame]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture() -> (Vec<Prediction>, Vec<Value>, Value, Value) {
        let p = serde_json::from_value(json!({
            "schema_version":"fixed_joint_future_oos.v2","event_id":"w1",
            "window_start_ms":1791048600000_i64,"target_settlement_ms":1791049200000_i64,
            "prediction_time_ms":1791048781000_i64,"model_sha256":"model","build_sha":"b",
            "session_id":"s","run_id":"r","strike_price":84000.,"m0_volatility_bps":10.,
            "m0_available_at_ms":1791048601000_i64,"m0_source_tier":"cached","phases":[],
            "p2":0.6,"p3":0.6,"path_features":[],"no_path_probability":null,
            "interactive_probability":0.6,"calibrated":false,"actionable":false
        }))
        .unwrap();
        let r = json!({"event_id":"w1","window_start_ms":1791048600000_i64,
            "target_ms":1791049200000_i64,"original":[0.6,0.4,0.],"final":[0.3348,0.6652,0.],
            "route":"DYNAMIC_TRADE_RANGE_ENHANCEMENT","dynamic_weight":1.,
            "decision":{"direction":"DOWN"},"range_eligible":true});
        (
            vec![p],
            vec![r],
            json!({"scored":22,"pending":1,"final":{"log_loss":0.6469,"up_auc":0.906,"up_brier":0.2278}}),
            json!({"input_healthy":true,"last_trade_age_ms":1800,"next_attempt_ms":1791049201000_i64}),
        )
    }
    #[test]
    fn trade_panel_shows_saved_expert_weight_and_paired_metrics_without_depth_claims() {
        let (p, mut r, mut report, progress) = fixture();
        r[0]["route"] = json!("DYNAMIC_TRADE_ENHANCEMENT");
        r[0]["expert_probability"] = json!(0.3);
        r[0]["dynamic_weight"] = json!(0.895);
        report["schema_version"] = json!(crate::available_trade_live::OOS_SCHEMA);
        report["original"] = json!({"log_loss":0.7,"up_auc":0.8,"up_brier":0.25});
        let lines = panel_lines(&PanelSnapshot {
            predictions: &p,
            settlements: &[],
            candidates: Some(&r),
            report: &report,
            progress: &progress,
            status: "PREDICTED",
            now: 1791049008000,
            pulse: "⠙",
        });
        assert!(
            lines[1].contains("专家30.0%") && lines[1].contains("权重89.5%"),
            "{lines:?}"
        );
        assert!(lines[3].contains("0.7000→0.6469"), "{lines:?}");
        assert!(lines[3].contains("0.8000→0.9060"), "{lines:?}");
        assert!(!lines.join(" ").contains("范围深度"));
    }
    #[test]
    fn panel_is_five_rows_with_saved_direction_probability_and_model_reason() {
        let (p, r, report, progress) = fixture();
        let before = r.clone();
        let lines = panel_lines(&PanelSnapshot {
            predictions: &p,
            settlements: &[],
            candidates: Some(&r),
            report: &report,
            progress: &progress,
            status: "PREDICTED",
            now: 1791049008000,
            pulse: "⠙",
        });
        for (line, label) in lines.iter().zip(["预测", "原因", "上次", "评估", "状态"]) {
            assert!(line.starts_with(label), "{lines:?}");
            assert!(!line.contains('\n'));
        }
        assert!(lines[0].contains("下跌 ↓ 66.5%"), "{}", lines[0]);
        assert!(
            lines[1].contains("成交＋范围深度增强") && lines[1].contains("60.0%→33.5%"),
            "{}",
            lines[1]
        );
        assert!(!lines.join(" ").contains("吸收"));
        assert!(lines[2].contains("有效22｜待结算1"));
        assert!(lines[3].contains("LogLoss 0.6469｜AUC 0.9060｜Brier 0.2278"));
        assert!(lines[4].contains("03:12") && lines[4].contains("仅供研究"));
        assert_eq!(r, before);
    }
    #[test]
    fn partial_m0_cannot_hide_missing_m2_m3_evidence_in_five_line_panel() {
        let (p, mut r, report, progress) = fixture();
        r[0]["route"] = json!("ORIGINAL_RANGE_INPUT_UNAVAILABLE");
        r[0]["input_rejection"] = json!("RANGE_DEPTH_PARTIAL");
        let start = p[0].window_start_ms;
        r[0]["window_start_ms"] = json!(start);
        let phase = |t| {
            json!({
                "received_at_ms":t,"generated_at_ms":t-1,
                "source_schema":"liquidity_api_snapshot.v2","symbol":"BTCUSDT",
                "source_run_id":"producer","run_id":"wall","config_hash":"hash",
                "depth_sequence_continuous":true,"depth_age_ms":42,"depth":null
            })
        };
        r[0]["phase_audit"] = json!([null, phase(start + 120000), phase(start + 180000)]);
        let before = r.clone();
        let lines = panel_lines(&PanelSnapshot {
            predictions: &p,
            settlements: &[],
            candidates: Some(&r),
            report: &report,
            progress: &progress,
            status: "PREDICTED",
            now: 1791049008000,
            pulse: "·",
        });
        assert!(lines[1].contains("深度不完整"), "{}", lines[1]);
        assert!(lines[1].contains("M2/M3深度字段缺失"), "{}", lines[1]);
        assert!(lines[1].contains("沿用原联合"));
        assert_eq!(lines.len(), 5);
        assert_eq!(r, before, "rendering must not mutate frozen evidence");
    }

    #[test]
    fn fallback_reasons_are_short_distinct_and_unpaired_is_not_base_fallback() {
        let (p, mut r, report, progress) = fixture();
        for (route, reason, expected) in [
            (
                "ORIGINAL_RANGE_INPUT_UNAVAILABLE",
                "RANGE_SOURCE_IDENTITY_MISSING",
                "行情源缺少身份，需升级",
            ),
            (
                "ORIGINAL_RANGE_INPUT_UNAVAILABLE",
                "RANGE_DEPTH_PARTIAL",
                "深度不完整",
            ),
            (
                "ORIGINAL_TRADE_INPUT_UNAVAILABLE",
                "DYNAMIC_FLOW_EMPTY_INTERVAL",
                "成交增强输入不足",
            ),
            ("ORIGINAL_DYNAMIC_GATE_ZERO", "", "增强权重为零"),
        ] {
            r[0]["route"] = json!(route);
            r[0]["input_rejection"] = json!(reason);
            let lines = panel_lines(&PanelSnapshot {
                predictions: &p,
                settlements: &[],
                candidates: Some(&r),
                report: &report,
                progress: &progress,
                status: "PREDICTED",
                now: 1791049008000,
                pulse: "·",
            });
            assert!(
                lines[1].contains(expected) && lines[1].contains("沿用原联合"),
                "{}",
                lines[1]
            );
        }
        r[0]["event_id"] = json!("other");
        let lines = panel_lines(&PanelSnapshot {
            predictions: &p,
            settlements: &[],
            candidates: Some(&r),
            report: &report,
            progress: &progress,
            status: "PREDICTED",
            now: 1791049008000,
            pulse: "·",
        });
        assert!(lines[0].contains("不可用"));
        assert!(lines[1].contains("候选未发布或未配对"));
        assert!(!lines[1].contains("沿用原联合"));
    }
    #[test]
    fn settlement_uses_saved_outcome_and_missing_metrics_are_not_zero() {
        let (p, r, mut report, progress) = fixture();
        let s = Settlement {
            event_id: "w1".into(),
            target_settlement_ms: p[0].target_settlement_ms,
            recorded_at_ms: p[0].target_settlement_ms + 1000,
            price: Some(84050.),
            source_as_of_ms: None,
            received_at_ms: None,
            settled_up: Some(false),
            flat: false,
            unavailable_reason: None,
            actionable: false,
        };
        report["final"] = Value::Null;
        let mut settlements = vec![s];
        let render = |ss: &[Settlement]| {
            panel_lines(&PanelSnapshot {
                predictions: &p,
                settlements: ss,
                candidates: Some(&r),
                report: &report,
                progress: &progress,
                status: "COLLECTING",
                now: 1791049210000,
                pulse: "·",
            })
        };
        assert!(render(&settlements)[2].contains("↓→↓ ✓"));
        assert!(render(&settlements)[3].contains("LogLoss --｜AUC --｜Brier --"));
        settlements[0].unavailable_reason = Some("SETTLEMENT_TRADE_STALE".into());
        assert!(render(&settlements)[2].contains("不可评估"));
        assert!(!render(&settlements)[2].contains('✓'));
    }
    #[test]
    fn waiting_and_stale_source_are_explicit_without_old_rejection_noise() {
        let progress = json!({"input_healthy":false,"prediction_due_ms":181000,"last_rejection":"SECOND_TRADE_STALE"});
        let lines = panel_lines(&PanelSnapshot {
            predictions: &[],
            settlements: &[],
            candidates: Some(&[]),
            report: &Value::Null,
            progress: &progress,
            status: "DEGRADED:SECOND_TRADE_STALE",
            now: 180000,
            pulse: "·",
        });
        assert!(lines[0].contains("等待"));
        assert!(lines[1].contains("成交输入过期"));
        assert!(lines[4].contains("输入受限"));
        assert!(!lines.join(" ").contains("SECOND_TRADE_STALE"));
    }
    #[test]
    fn redraw_reuses_five_rows_and_restores_terminal_on_finish() {
        let rows = ["预测", "原因\n第二行\x1b[2J", "上次", "评估", "状态"].map(str::to_owned);
        let mut renderer = PanelRenderer::default();
        let first = renderer.render(&rows);
        assert_eq!(first.matches('\n').count(), 4);
        assert!(!first.contains("\x1b[2J"));
        assert!(!first.contains("\x1b[4A"));
        assert!(first.ends_with("\x1b[?7h"));
        let next = renderer.render(&rows);
        assert!(next.starts_with("\r\x1b[4A"));
        assert_eq!(next.matches('\n').count(), 4);
        assert_eq!(renderer.finish(), "\x1b[?7h\n");
        assert_eq!(renderer.finish(), "");
    }
    #[test]
    fn spinner_advances_only_on_new_observed_trade() {
        let mut p = MarketPulse::default();
        p.observe(Some(100));
        let first = p.glyph();
        p.observe(Some(100));
        assert_eq!(p.glyph(), first);
        p.observe(None);
        assert_eq!(p.glyph(), first);
        p.observe(Some(101));
        assert_ne!(p.glyph(), first);
    }
}
