use serde_json::{Value, json};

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
    for (side, label) in [("bid", "买侧墙"), ("ask", "卖侧墙")] {
        let w = &row["wall_phases"][1]["dynamic_wall"][side];
        s.push_str(&format!(
            "\n【{label}事实】距离 {}bps｜撤单 {}%｜成交 {}%｜补单 {}%",
            number(&w["current_distance_bps"], 1.),
            number(&w["cancellation_ratio"], 100.),
            number(&w["execution_ratio"], 100.),
            number(&w["refill_ratio"], 100.)
        ));
    }
    s.push_str("\n【证据边界】双侧事实不等于未来方向；未计算独立反证评分，缺失不代表压力为零");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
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
