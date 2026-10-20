use crate::fixed_joint_oos::{Prediction, Settlement};
use serde_json::{json, Value};

pub(crate) fn matched_candidate<'a>(p: &Prediction, row: Option<&'a Value>) -> Option<&'a Value> {
    row.filter(|r| {
        r["event_id"].as_str() == Some(p.event_id.as_str())
            && r["window_start_ms"].as_i64() == Some(p.window_start_ms)
            && r["target_ms"].as_i64() == Some(p.target_settlement_ms)
            && r["original"][0].as_f64() == Some(p.interactive_probability)
    })
}

fn saved_direction(row: Option<&Value>) -> &'static str {
    match row.and_then(|r| r["decision"]["direction"].as_str()) {
        Some("UP") => "上涨 ↑",
        Some("DOWN") => "下跌 ↓",
        Some("FLAT") => "平价",
        Some("NEUTRAL") => "无倾向",
        _ => "不可用",
    }
}

fn route_label(row: &Value) -> &'static str {
    match row["route"].as_str() {
        Some("ACTIVE_WALL_EXPERT") => "活跃墙增强",
        Some("V3_WALL_ENHANCEMENT") => "V3墙增强",
        Some("DYNAMIC_TRADE_RANGE_ENHANCEMENT") => "成交＋范围深度动态增强",
        Some("DYNAMIC_TRADE_ENHANCEMENT") => "成交动态增强",
        Some("ORIGINAL_DYNAMIC_GATE_ZERO") => "动态门控权重为零，沿用原联合",
        Some("ORIGINAL_RANGE_INPUT_UNAVAILABLE") => "范围深度输入不完整，沿用配套原联合",
        Some("ORIGINAL_TRADE_INPUT_UNAVAILABLE") => "成交增强输入不可用，沿用配套原联合",
        Some("ORIGINAL_NO_ELIGIBLE_WALL") => "无合格墙，沿用原联合",
        Some("ORIGINAL_EXPERT_INPUT_UNAVAILABLE") => "墙输入不可用，沿用原联合",
        _ => "依据不可用",
    }
}

/// Pure projection of the frozen candidate. Verbosity changes neither identity
/// nor probabilities; missing candidate evidence is never replaced by the base.
pub fn compact_prediction_card(p: &Prediction, row: Option<&Value>, verbose: bool) -> String {
    let title = format!(
        "【联合预测】{} → {}",
        time(&json!(p.window_start_ms)),
        time(&json!(p.target_settlement_ms))
    );
    let Some(row) = matched_candidate(p, row) else {
        return format!(
            "{title}\n最终预测不可用｜候选未发布或配对不一致；原联合独立留档\n仅供研究｜NO TRADE"
        );
    };
    let mut text = format!(
        "{title}\n预测：{}｜上涨 {}%｜下跌 {}%｜平价 {}%\n原联合上涨：{}% → 最终 {}%｜{}\n起始基准价：{:.2}｜判定：{}\n结算按窗口T0+10分钟，不是判定后10分钟｜仅供研究｜NO TRADE",
        saved_direction(Some(row)),
        number(&row["final"][0], 100.),
        number(&row["final"][1], 100.),
        number(&row["final"][2], 100.),
        number(&row["original"][0], 100.),
        number(&row["final"][0], 100.),
        route_label(row),
        p.strike_price,
        time(&row["prediction_time_ms"])
    );
    if row["wall_input_audit"].is_object() {
        let book = if row["wall_input_audit"]["near_book_used_by_expert"] == true {
            "近价盘口已用于概率"
        } else if row["near_book_phases"][1]["evidence"].is_object() {
            "近价盘口已留档（未用于概率）"
        } else {
            "近价盘口证据不可用"
        };
        let reason = row["input_rejection"].as_str().unwrap_or_else(|| {
            if row["wall_input_audit"]["expert_used"] == true {
                "合格墙特征已进入专家"
            } else {
                "无合格墙，保留原联合"
            }
        });
        text.push_str(&format!("\n盘口证据：{book}｜{reason}"));
    }
    if row["candidate_input_audit"].is_object() {
        let phase = &row["candidate_input_audit"]["phases"][1];
        match phase["status"].as_str() {
            Some("OBSERVATION_ONLY" | "PARTIAL" | "USED_BY_V3") => {
                let count = |side: &str, field: &str| {
                    phase[side][field]
                        .as_u64()
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "未知".into())
                };
                let truncated =
                    if phase["bid"]["truncated"] == true || phase["ask"]["truncated"] == true {
                        "｜明细截断"
                    } else {
                        ""
                    };
                text.push_str(&format!(
                    "\nV3候选：买侧单档{}/价格带{}｜卖侧单档{}/价格带{}{}｜{}",
                    count("bid", "single_levels"),
                    count("bid", "adjacent_bands"),
                    count("ask", "single_levels"),
                    count("ask", "adjacent_bands"),
                    truncated,
                    if row["candidate_input_audit"]["used_by_frozen_expert"] == true {
                        "已用于概率"
                    } else {
                        "未用于概率"
                    }
                ));
            }
            Some("UNSUPPORTED_POLICY") => text.push_str("\nV3候选：协议不兼容｜未用于概率"),
            _ => text.push_str("\nV3候选：证据不可用｜未用于概率"),
        }
    }
    if row["feature_protocol"] == crate::available_trade_live::FEATURE_PROTOCOL {
        text.push_str(&format!(
            "\n成交专家看涨 {}%｜动态权重 {}%｜{}",
            number(&row["expert_probability"], 100.),
            number(&row["dynamic_weight"], 100.),
            row["input_rejection"]
                .as_str()
                .unwrap_or("仅成交增强；不依赖200bps，不代表墙吸收")
        ));
    } else if row["feature_protocol"] == crate::dynamic_joint_live::bundle::FEATURE_PROTOCOL {
        text.push_str(&format!(
            "\n动态权重 {}%｜20/100/200bps：{}｜{}",
            number(&row["dynamic_weight"], 100.),
            if row["range_eligible"] == true {
                "三阶段输入合格"
            } else {
                "未合格"
            },
            row["input_rejection"]
                .as_str()
                .unwrap_or("模型条件权重；不代表同墙吸收")
        ));
        if verbose {
            text.push_str("\n成交：M2/M3的5/15/30秒压力与价格响应已冻结｜历史/实时源口径尚未验证");
        }
    } else if verbose {
        append_evidence(&mut text, row);
    }
    text
}

/// Compare saved directions against the authoritative settlement flag. Do not
/// infer actual direction from display prices or rescore/alter the OOS ledger.
pub fn paired_settlement_card(
    s: &Settlement,
    p: Option<&Prediction>,
    row: Option<&Value>,
) -> String {
    let p =
        p.filter(|p| p.event_id == s.event_id && p.target_settlement_ms == s.target_settlement_ms);
    let row = p.and_then(|p| matched_candidate(p, row));
    let final_direction = saved_direction(row);
    let original_direction = p
        .map(|p| crate::fixed_joint_oos_display::direction(p.interactive_probability))
        .unwrap_or("不可用");
    let actual =
        if s.unavailable_reason.is_some() || s.price.is_none_or(|v| !v.is_finite() || v <= 0.) {
            "不可用"
        } else {
            match (s.settled_up, s.flat) {
                (Some(true), false) => "上涨 ↑",
                (Some(false), false) => "下跌 ↓",
                (None, true) => "平价",
                _ => "不可用",
            }
        };
    let outcome = |predicted: &str| match actual {
        "不可用" => "不可评估",
        "平价" => "不计二元评分",
        _ => match predicted {
            "上涨 ↑" | "下跌 ↓" if predicted == actual => "命中",
            "上涨 ↑" | "下跌 ↓" => "未命中",
            "平价" => "未给涨跌方向",
            "无倾向" => "无方向倾向",
            _ => "不可评估",
        },
    };
    let result = outcome(final_direction);
    let badge = match result {
        "命中" => "命中 ✓",
        "未命中" => "未命中 ✗",
        other => other,
    };
    let strike = p
        .map(|p| format!("{:.2}", p.strike_price))
        .unwrap_or_else(|| "不可用".into());
    let price = s
        .price
        .filter(|v| v.is_finite() && *v > 0.)
        .map(|v| format!("{v:.2}"))
        .unwrap_or_else(|| "不可用".into());
    let prices = if p.is_some() && s.price.is_some() {
        format!("起始基准 → 结算价格：{strike} → {price}")
    } else {
        format!("起始基准价：{strike}｜结算价：{price}")
    };
    let reason = s
        .unavailable_reason
        .as_ref()
        .map(|r| format!("\n原因：{r}"))
        .unwrap_or_default();
    format!(
        "【结算对照】{}\n预测：{final_direction}｜实际：{actual}｜{badge}\n{prices}\n原联合：{}｜最终：{result}{reason}",
        time(&json!(s.target_settlement_ms)),
        outcome(original_direction)
    )
}

pub fn paired_evaluation_card(report: &Value) -> String {
    let count = |key: &str| {
        report[key]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "--".into())
    };
    let metric = |model: &str, key: &str| {
        report[model][key]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.)
            .map(|v| format!("{v:.4}"))
            .unwrap_or_else(|| "--".into())
    };
    format!(
        "【累计OOS｜{}】\n有效 {}｜待结算 {}｜{} {}｜平价 {}｜不可用 {}｜未配对 {}\n最终 Log Loss {}｜AUC {}｜Brier {}\n原联合 Log Loss {}｜方向修正 {}｜新增误判 {}（累计沿用二元评分口径）",
        report["model_label"].as_str().unwrap_or("原联合＋活跃墙"),
        count("scored"),
        count("pending"),
        if report["schema_version"] == "joint_full_range_dynamic_oos.v1"
            || report["schema_version"] == crate::available_trade_live::OOS_SCHEMA
        {
            "动态增强有效"
        } else {
            "墙介入有效"
        },
        count("wall_scored"),
        count("flat"),
        count("unavailable"),
        count("original_without_candidate"),
        metric("final", "log_loss"),
        metric("final", "up_auc"),
        metric("final", "up_brier"),
        metric("original", "log_loss"),
        count("repaired"),
        count("harmed")
    )
}

/// Persisted at inference, before sealing. This does not grant execution authority.
pub fn decision_metadata(row: &Value) -> Value {
    let p = (
        row["final"][0].as_f64(),
        row["final"][1].as_f64(),
        row["final"][2].as_f64(),
    );
    let direction = match p {
        (Some(u), Some(d), Some(f)) if u.is_finite() && d.is_finite() && f.is_finite() => {
            if u > d && u > f {
                "UP"
            } else if d > u && d > f {
                "DOWN"
            } else if f > u && f > d {
                "FLAT"
            } else {
                "NEUTRAL"
            }
        }
        _ => "UNAVAILABLE",
    };
    let delta = row["final"][0]
        .as_f64()
        .zip(row["original"][0].as_f64())
        .map(|(a, b)| (a - b) * 100.);
    json!({"action":"NO_ENTRY","release_reason":"RESEARCH_NOT_RELEASED","direction":direction,"up_change_pp":delta})
}
fn number(v: &Value, scale: f64) -> String {
    v.as_f64()
        .filter(|x| x.is_finite())
        .map(|x| format!("{:.2}", x * scale))
        .unwrap_or_else(|| "不可用".into())
}
fn time(v: &Value) -> String {
    v.as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "不可用".into())
}

fn nonnegative(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x >= 0.)
}

fn refill_text(wall: &Value) -> String {
    match nonnegative(&wall["execution_ratio"]) {
        Some(0.) => "不可计算（无墙匹配成交）".into(),
        Some(_) => nonnegative(&wall["refill_ratio"])
            .map(|r| format!("{:.2}%", r * 100.))
            .unwrap_or_else(|| "不可用".into()),
        None => "不可用".into(),
    }
}

fn trade_text(row: &Value) -> String {
    let phase = &row["wall_phases"][1];
    let flow = if row.get("trade_phases").is_some() {
        &row["trade_phases"][1]
    } else {
        &phase["trade_flow"]
    };
    let quantities = if row.get("trade_phases").is_some() || flow.is_object() {
        nonnegative(&flow["aggressive_buy_quantity"])
            .zip(nonnegative(&flow["aggressive_sell_quantity"]))
    } else {
        // Old sealed records saved the same five-second market totals on each
        // side. These are NOT wall-matched executions. Never treat absence as 0.
        let w = &phase["dynamic_wall"];
        nonnegative(&w["ask"]["attack_quantity"])
            .zip(nonnegative(&w["ask"]["opposite_quantity"]))
            .or_else(|| {
                nonnegative(&w["bid"]["opposite_quantity"])
                    .zip(nonnegative(&w["bid"]["attack_quantity"]))
            })
    };
    match quantities {
        Some((0., 0.)) => "【主动成交·最近5秒】未记录成交；不等于市场零成交".into(),
        Some((buy, sell)) => format!(
            "【主动成交·最近5秒】主动买入 {buy:.3} BTC｜主动卖出 {sell:.3} BTC｜已记录流量，非墙成交归因"
        ),
        None => "【主动成交·最近5秒】主动成交不可用；不作零成交解释".into(),
    }
}
pub fn prediction_panel(row: &Value) -> String {
    let direction = match row["decision"]["direction"].as_str() {
        Some("UP") => "偏多",
        Some("DOWN") => "偏空",
        Some("FLAT") => "平价",
        Some("NEUTRAL") => "无明确方向",
        _ => "不可用（旧记录未保存）",
    };
    let route = match row["route"].as_str() {
        Some("ACTIVE_WALL_EXPERT") => "活跃墙专家介入",
        Some("V3_WALL_ENHANCEMENT") => "V3墙增强介入（静态候选及跨阶段变化）",
        Some("ORIGINAL_NO_ELIGIBLE_WALL") => "无合格墙，沿用原联合",
        Some("ORIGINAL_EXPERT_INPUT_UNAVAILABLE") => "专家输入不可用，沿用原联合",
        _ => "不可用",
    };
    let delta = row["decision"]["up_change_pp"]
        .as_f64()
        .map(|x| format!("{x:+.2}"))
        .unwrap_or_else(|| "不可用".into());
    let mut s = format!(
        "【最终结论】不入场｜模型方向：{direction}\n【准入原因】研究模型未获实盘放行｜不自动下单\n【概率】上涨 {}%｜下跌 {}%｜平价 {}%\n【概率对照】原联合上涨 {}% → 最终 {}%｜变化 {delta} 个百分点\n【模型依据】{route}；变化是模型输出对照，不是墙的因果贡献\n【时间】判定 {}｜结算 {}（原窗口T0+10分钟，非入场后10分钟）",
        number(&row["final"][0], 100.),
        number(&row["final"][1], 100.),
        number(&row["final"][2], 100.),
        number(&row["original"][0], 100.),
        number(&row["final"][0], 100.),
        time(&row["prediction_time_ms"]),
        time(&row["target_ms"])
    );
    append_evidence(&mut s, row);
    s
}

fn append_evidence(s: &mut String, row: &Value) {
    for (side, label) in [("bid", "被动买单墙（Bid）"), ("ask", "被动卖单墙（Ask）")]
    {
        let w = &row["wall_phases"][1]["dynamic_wall"][side];
        let status = if w.is_null() {
            Some("无当前墙证据")
        } else {
            match w["visible_wall_count"].as_u64() {
                Some(0)
                    if w["book_presence"]["visible"] == true
                        && w["book_presence"]["qualified_as_wall"] == false =>
                {
                    Some("挂单仍在，但未达墙门槛；未送入冻结墙专家")
                }
                Some(0) => Some("仅历史墙，非当前挂单"),
                None => Some("活跃性不可用"),
                Some(_) => None,
            }
        };
        if let Some(status) = status {
            s.push_str(&format!("\n【{label}】{status}"));
            continue;
        }
        s.push_str(&format!(
            "\n【{label}】距离 {}bps｜撤单归因 {}%｜墙成交归因 {}%｜补单/成交 {}",
            number(&w["current_distance_bps"], 1.),
            number(&w["cancellation_ratio"], 100.),
            number(&w["execution_ratio"], 100.),
            refill_text(w)
        ));
    }
    s.push('\n');
    s.push_str(&trade_text(row));
    s.push_str("\n【证据边界】墙不一定在买一/卖一；挂单侧不等于主动成交方向。撤单/墙成交归因占墙峰值量；成交展示不代表已接入独立成交增强模型");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_card_distinguishes_v3_candidates_from_trained_wall_intervention() {
        let (p, _, mut row) = paired_fixture();
        row["wall_input_audit"] = json!({"expert_used":false});
        row["candidate_input_audit"] = json!({"policy_version":"absolute_or_local_with_adjacent_bands.v3",
            "used_by_frozen_expert":false,"phases":[null,{"status":"OBSERVATION_ONLY",
                "bid":{"single_levels":2,"adjacent_bands":1,"truncated":false},
                "ask":{"single_levels":1,"adjacent_bands":0,"truncated":true}}]});
        let text = compact_prediction_card(&p, Some(&row), false);
        assert!(text.contains("V3候选：买侧单档2/价格带1"), "{text}");
        assert!(
            text.contains("卖侧单档1/价格带0")
                && text.contains("明细截断")
                && text.contains("未用于概率")
        );
        assert!(text.lines().count() <= 7);
    }

    #[test]
    fn compact_card_distinguishes_saved_book_from_expert_input() {
        let (p, _, mut row) = paired_fixture();
        row["wall_input_audit"] = json!({"expert_used":false,"near_book_used_by_expert":false});
        row["near_book_phases"] =
            json!([null,{"evidence":{"schema_version":"near_book_evidence.v1"}}]);
        row["input_rejection"] = json!("WALL_SIDE_NOT_CURRENT:bid");
        let text = compact_prediction_card(&p, Some(&row), false);
        assert!(text.contains("近价盘口已留档（未用于概率）"));
        assert!(text.contains("WALL_SIDE_NOT_CURRENT:bid"));
        assert!(text.lines().count() <= 7);
    }
    #[test]
    fn dynamic_card_shows_learned_weight_and_does_not_claim_wall_absorption() {
        let (p, _, mut row) = paired_fixture();
        row["feature_protocol"] = json!(crate::dynamic_joint_live::bundle::FEATURE_PROTOCOL);
        row["route"] = json!("DYNAMIC_TRADE_RANGE_ENHANCEMENT");
        row["dynamic_weight"] = json!(1.);
        row["range_eligible"] = json!(true);
        let text = compact_prediction_card(&p, Some(&row), true);
        assert!(text.contains("动态权重 100.00%"));
        assert!(text.contains("20/100/200bps"));
        assert!(!text.contains("被动买单墙"));
        row["route"] = json!("ORIGINAL_RANGE_INPUT_UNAVAILABLE");
        row["range_eligible"] = json!(false);
        row["input_rejection"] = json!("RANGE_DEPTH_PARTIAL");
        assert!(compact_prediction_card(&p, Some(&row), false).contains("RANGE_DEPTH_PARTIAL"));
    }

    #[test]
    fn subthreshold_presence_is_not_reported_as_only_historical_or_model_input() {
        let row = json!({"wall_phases":[null,{"dynamic_wall":{"bid":{
            "visible_wall_count":0,"book_presence":{"visible":true,"qualified_as_wall":false}
        },"ask":null}}]});
        let text = prediction_panel(&row);
        assert!(text.contains("挂单仍在，但未达墙门槛"));
        assert!(!text.contains("仅历史墙，非当前挂单"));
    }

    fn paired_fixture() -> (
        crate::fixed_joint_oos::Prediction,
        crate::fixed_joint_oos::Settlement,
        Value,
    ) {
        let p = serde_json::from_value(json!({
            "schema_version":"fixed_joint_future_oos.v1","event_id":"window-1",
            "window_start_ms":1791048600000_i64,"target_settlement_ms":1791049200000_i64,
            "prediction_time_ms":1791048781000_i64,"model_sha256":"original","build_sha":"build",
            "session_id":"s","run_id":"r","strike_price":84000.,"m0_volatility_bps":10.,
            "m0_available_at_ms":1791048601000_i64,"m0_source_tier":"cached","phases":[],
            "p2":0.6,"p3":0.6,"path_features":[],"no_path_probability":0.6,
            "interactive_probability":0.6,"calibrated":false,"actionable":false
        }))
        .unwrap();
        let s = serde_json::from_value(json!({
            "event_id":"window-1","target_settlement_ms":1791049200000_i64,
            "recorded_at_ms":1791049201500_i64,"price":83950.,"source_as_of_ms":1791049200000_i64,
            "received_at_ms":1791049201000_i64,"settled_up":false,"flat":false,
            "unavailable_reason":null,"actionable":false
        }))
        .unwrap();
        let mut row = json!({"event_id":"window-1","window_start_ms":1791048600000_i64,
            "target_ms":1791049200000_i64,"prediction_time_ms":1791048781200_i64,
            "original":[0.6,0.4,0.],"final":[0.3348,0.6652,0.],"route":"ACTIVE_WALL_EXPERT"});
        row["decision"] = decision_metadata(&row);
        (p, s, row)
    }

    #[test]
    fn compact_prediction_keeps_final_probability_and_hides_optional_evidence() {
        let (p, _, row) = paired_fixture();
        let before = row.clone();
        let text = compact_prediction_card(&p, Some(&row), false);
        assert!(text.contains("【联合预测】"), "{text}");
        assert!(text.contains("预测：下跌 ↓"), "{text}");
        assert!(text.contains("上涨 33.48%｜下跌 66.52%"), "{text}");
        assert!(text.contains("60.00% → 最终 33.48%"), "{text}");
        assert!(text.contains("84000.00"));
        assert!(text.contains("T0+10分钟") && text.contains("NO TRADE"));
        assert!(!text.contains("被动卖单墙") && !text.contains("主动成交"));
        assert!(text.lines().count() <= 7, "{text}");
        assert!(compact_prediction_card(&p, Some(&row), true).contains("主动成交"));
        assert_eq!(row, before);
    }

    #[test]
    fn paired_settlement_compares_frozen_final_not_original() {
        let (p, mut s, row) = paired_fixture();
        let text = paired_settlement_card(&s, Some(&p), Some(&row));
        assert!(
            text.contains("预测：下跌 ↓｜实际：下跌 ↓｜命中 ✓"),
            "{text}"
        );
        assert!(text.contains("84000.00 → 83950.00"), "{text}");
        assert!(text.contains("原联合：未命中｜最终：命中"), "{text}");
        assert!(!text.contains("Some(") && !text.contains("None"));
        s.settled_up = Some(true);
        s.price = Some(84050.);
        let text = paired_settlement_card(&s, Some(&p), Some(&row));
        assert!(
            text.contains("预测：下跌 ↓｜实际：上涨 ↑｜未命中 ✗"),
            "{text}"
        );
        assert!(text.contains("原联合：命中｜最终：未命中"));
    }

    #[test]
    fn paired_comparison_never_substitutes_missing_or_mismatched_candidate() {
        let (p, s, mut row) = paired_fixture();
        for field in ["event_id", "target_ms", "window_start_ms"] {
            let mut wrong = row.clone();
            wrong[field] = json!("wrong");
            for candidate in [None, Some(&wrong)] {
                let text = paired_settlement_card(&s, Some(&p), candidate);
                assert!(text.contains("最终：不可评估"), "{text}");
                assert!(!text.contains("命中 ✓") && !text.contains("未命中 ✗"));
                assert!(compact_prediction_card(&p, candidate, false).contains("最终预测不可用"));
            }
        }
        row["decision"] = Value::Null;
        assert!(paired_settlement_card(&s, Some(&p), Some(&row)).contains("最终：不可评估"));
        let mut other = s.clone();
        other.event_id = "other".into();
        let text = paired_settlement_card(&other, Some(&p), Some(&row));
        assert!(text.contains("基准价：不可用"), "{text}");
        assert!(text.contains("原联合：不可评估"));
    }

    #[test]
    fn paired_flat_unavailable_and_neutral_are_not_misses() {
        let (p, mut s, mut row) = paired_fixture();
        s.settled_up = None;
        s.flat = true;
        s.price = Some(p.strike_price);
        let text = paired_settlement_card(&s, Some(&p), Some(&row));
        assert!(text.contains("实际：平价｜不计二元评分"), "{text}");
        assert!(!text.contains("未命中"));
        s.flat = false;
        s.price = None;
        s.unavailable_reason = Some("SOURCE_GAP".into());
        let text = paired_settlement_card(&s, Some(&p), Some(&row));
        assert!(text.contains("实际：不可用｜不可评估"), "{text}");
        assert!(text.contains("SOURCE_GAP") && text.contains("结算价：不可用"));
        assert!(!text.contains("未命中"));
        s.settled_up = Some(false);
        s.price = Some(83950.);
        s.unavailable_reason = None;
        for direction in ["NEUTRAL", "FLAT", "UNAVAILABLE"] {
            row["decision"]["direction"] = json!(direction);
            let text = paired_settlement_card(&s, Some(&p), Some(&row));
            assert!(!text.contains("未命中 ✗"), "{text}");
        }
    }

    #[test]
    fn compact_evaluation_preserves_sample_basis_and_missing_auc() {
        let report = json!({"scored":22,"pending":1,"wall_scored":3,"flat":1,"unavailable":2,
            "original_without_candidate":4,"repaired":2,"harmed":1,
            "final":{"log_loss":0.62,"up_auc":null,"up_brier":0.22},"original":{"log_loss":0.64}});
        let text = paired_evaluation_card(&report);
        assert!(text.contains("有效 22｜待结算 1｜墙介入有效 3"), "{text}");
        assert!(text.contains("Log Loss 0.6200｜AUC --｜Brier 0.2200"));
        assert!(text.contains("修正 2｜新增误判 1") && text.contains("二元"));
        assert!(text.contains("未配对 4"));
    }

    fn evidence_row() -> Value {
        json!({"wall_phases":[null,{"dynamic_wall":{
            "ask":{"side":"Above","visible_wall_count":1,"current_distance_bps":0.005889,
                "cancellation_ratio":0.5021,"execution_ratio":0.0,"refill_ratio":0.0,
                "attack_quantity":1.04,"opposite_quantity":0.087},
            "bid":null}}]})
    }

    #[test]
    fn panel_distinguishes_market_trades_from_passive_wall_execution() {
        let row = evidence_row();
        let before = row.clone();
        let s = prediction_panel(&row);
        assert!(s.contains("被动卖单墙（Ask）"), "{s}");
        assert!(s.contains("墙成交归因 0.00%"), "{s}");
        assert!(s.contains("补单/成交 不可计算"), "{s}");
        assert!(s.contains("主动买入 1.040 BTC"), "{s}");
        assert!(s.contains("主动卖出 0.087 BTC"), "{s}");
        assert!(s.contains("最近5秒"), "{s}");
        assert_eq!(row, before, "display must not change frozen evidence");
    }

    #[test]
    fn panel_keeps_missing_historical_and_measured_zero_evidence_distinct() {
        let mut row = evidence_row();
        row["wall_phases"][1]["dynamic_wall"]["ask"]["execution_ratio"] = json!(0.2);
        assert!(prediction_panel(&row).contains("补单/成交 0.00%"));
        row["wall_phases"][1]["dynamic_wall"]["ask"]["visible_wall_count"] = json!(0);
        assert!(prediction_panel(&row).contains("仅历史墙，非当前挂单"));
        row["wall_phases"][1]["dynamic_wall"]["ask"] = Value::Null;
        let s = prediction_panel(&row);
        assert!(s.contains("主动成交不可用"));
        assert!(!s.contains("主动买入 0.000"));
    }

    #[test]
    fn panel_shows_saved_flow_even_without_walls_and_never_hides_invalid_new_flow() {
        let mut row = json!({"wall_phases":[null,{"dynamic_wall":{"bid":null,"ask":null},
            "trade_flow":{"aggressive_buy_quantity":1.04,"aggressive_sell_quantity":0.087}}]});
        assert!(prediction_panel(&row).contains("主动买入 1.040 BTC"));
        row["wall_phases"][1]["trade_flow"] = json!({"status":"INVALID_TRADE_EVIDENCE"});
        assert!(prediction_panel(&row).contains("主动成交不可用"));
        row["wall_phases"][1]["trade_flow"] =
            json!({"aggressive_buy_quantity":0.,"aggressive_sell_quantity":0.});
        assert!(prediction_panel(&row).contains("不等于市场零成交"));
    }
    #[test]
    fn panel_shows_independent_trade_evidence_without_wall_phases() {
        let mut row = json!({"wall_phases":[null,null],"trade_phases":[null,
            {"aggressive_buy_quantity":1.04,"aggressive_sell_quantity":0.087}]});
        assert!(prediction_panel(&row).contains("主动买入 1.040 BTC"));
        row["trade_phases"][1] = json!({"status":"INVALID_TRADE_EVIDENCE"});
        assert!(prediction_panel(&row).contains("主动成交不可用"));
    }
    #[test]
    fn direction_and_gate_are_distinct() {
        for (p, expected) in [
            (json!([0.6, 0.3, 0.1]), "UP"),
            (json!([0.2, 0.7, 0.1]), "DOWN"),
            (json!([0.1, 0.1, 0.8]), "FLAT"),
            (json!([0.5, 0.5, 0.0]), "NEUTRAL"),
        ] {
            let row = json!({"final":p,"original":[0.5,0.5,0.0]});
            let d = decision_metadata(&row);
            assert_eq!(d["direction"], expected);
            assert_eq!(d["action"], "NO_ENTRY");
        }
    }
    #[test]
    fn panel_projects_saved_decision_and_marks_missing_evidence() {
        let mut row = json!({"final":[0.6,0.4,0.0],"original":[0.5,0.5,0.0],"route":"ORIGINAL_NO_ELIGIBLE_WALL"});
        row["decision"] = decision_metadata(&row);
        let s = prediction_panel(&row);
        assert!(s.contains("不入场"));
        assert!(s.contains("偏多"));
        assert!(s.contains("不可用"));
        assert!(s.contains("+10.00"));
        row["decision"]["direction"] = json!("DOWN");
        assert!(prediction_panel(&row).contains("偏空"));
        assert!(prediction_panel(&json!({})).contains("未保存"));
    }
}
