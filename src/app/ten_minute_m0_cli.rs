use std::{fs, path::Path};

use chrono::{Local, TimeZone, Utc};

use super::ten_minute_m0_probability::{M0_RUNTIME_SCHEMA_VERSION, M0RuntimeSnapshotV1};
use crate::{
    config::TenMinuteM0ProbabilityConfig,
    research::{
        ten_minute_m0_probability::M0CandidateAudit,
        ten_minute_m0_validation::M0ProbabilityReadiness,
    },
};

pub fn format_m0_candidate_audits(channel: &str, audits: &[M0CandidateAudit]) -> String {
    audits
        .iter()
        .map(|audit| {
            let metrics = &audit.selection_metrics;
            format!(
                "[M0候选:{channel}] {} · width={} · OOF={} · slope={} · Brier={}（常数={} / 结构={}） · LogLoss={}（常数={} / 结构={}） · {}",
                match audit.family {
                    crate::alpha::M0CandidateFamily::CoreLinear => "core_linear",
                    crate::alpha::M0CandidateFamily::AllLinear => "all_linear",
                    crate::alpha::M0CandidateFamily::FullGam => "full_gam",
                },
                audit.encoded_width,
                audit.oof_events,
                optional_metric(audit.platt_slope),
                optional_metric(metrics.brier),
                optional_metric(metrics.constant_brier),
                optional_metric(metrics.raw_structural_brier),
                optional_metric(metrics.log_loss),
                optional_metric(metrics.constant_log_loss),
                optional_metric(metrics.raw_structural_log_loss),
                if audit.blockers.is_empty() {
                    "通过选择门禁".to_string()
                } else {
                    format!("拒绝={}", audit.blockers.join(";"))
                },
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn optional_metric(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.6}"))
        .unwrap_or_else(|| "NA".to_string())
}

pub fn format_m0_runtime_file(path: &Path, now_ms: i64) -> String {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return "[M0概率] 等待主管道数据源".to_string();
        }
        Err(error) => return format!("[M0概率] 运行快照不可读 · {error}"),
    };
    let snapshot: M0RuntimeSnapshotV1 = match serde_json::from_slice(&bytes) {
        Ok(snapshot) => snapshot,
        Err(error) => return format!("[M0概率] 运行快照不可读 · {error}"),
    };
    if snapshot.schema_version != M0_RUNTIME_SCHEMA_VERSION {
        return format!("[M0概率] 运行快照版本不兼容 · {}", snapshot.schema_version);
    }
    format_m0_runtime_snapshot(&snapshot, now_ms)
}

pub fn format_m0_runtime_snapshot(snapshot: &M0RuntimeSnapshotV1, now_ms: i64) -> String {
    let window_start = format_clock(snapshot.window_start_ms);
    let window_end = format_clock(snapshot.target_settlement_ms);
    let validated = snapshot.internal.available
        && snapshot.validation.readiness == M0ProbabilityReadiness::FutureOosPassed
        && snapshot.validation.blockers.is_empty();
    let internal_line = match (
        snapshot.internal.up_probability,
        snapshot.internal.down_probability,
    ) {
        (Some(up), Some(down)) if snapshot.internal.available => format!(
            "[M0概率] {window_start}–{window_end} · {} UP {:.1}% / DOWN {:.1}%",
            if validated { "预测" } else { "Internal" },
            up * 100.0,
            down * 100.0,
        ),
        _ => format!(
            "[M0概率] {window_start}–{window_end} · Internal不可用 · {}",
            display_blockers(&snapshot.internal.blockers)
        ),
    };
    let status_line = if validated {
        format!(
            "状态：已通过未来 OOS · 独立验证 {} · Brier {:.3} · Log Loss {:.3} · ECE {:.3}",
            snapshot.validation.future_events,
            snapshot.validation.metrics.brier,
            snapshot.validation.metrics.log_loss,
            snapshot.validation.metrics.ece,
        )
    } else {
        format!(
            "状态：OOS验证中 · 独立验证 {}/{} · Brier {:.3} · Log Loss {:.3} · ECE {:.3}",
            snapshot.validation.future_events,
            snapshot.validation.required_future_events,
            snapshot.validation.metrics.brier,
            snapshot.validation.metrics.log_loss,
            snapshot.validation.metrics.ece,
        )
    };
    let poly_line = if snapshot.poly.available {
        match (snapshot.poly.up_probability, snapshot.poly.down_probability) {
            (Some(up), Some(down)) => format!(
                "[Poly增强] UP {:.1}% / DOWN {:.1}% · 模型 {}",
                up * 100.0,
                down * 100.0,
                snapshot.poly.model_version.as_deref().unwrap_or("unknown"),
            ),
            _ => "[Poly增强] 当前不可用 · 概率缺失".to_string(),
        }
    } else if snapshot
        .poly
        .blockers
        .iter()
        .any(|value| value == "poly_quote_stale")
    {
        format!(
            "[Poly增强] 当前不可用 · 报价陈旧 {:.1}s",
            snapshot.poly_quote_age_ms.unwrap_or_default() as f64 / 1_000.0
        )
    } else {
        format!(
            "[Poly增强] 当前不可用 · {}",
            display_blockers(&snapshot.poly.blockers)
        )
    };
    let model_line = format!(
        "模型：{} · 协议 {}",
        snapshot
            .internal
            .model_version
            .as_deref()
            .unwrap_or("Internal未加载"),
        short_protocol(&snapshot.protocol_hash),
    );
    let age_ms = now_ms.saturating_sub(snapshot.generated_at_ms).max(0);
    let data_line = format!(
        "数据：快照年龄 {:.1}s · 盘口{}",
        age_ms as f64 / 1_000.0,
        if snapshot.order_book_ready {
            "就绪"
        } else {
            "不可用"
        }
    );
    let blocker_line = format!("阻断：{}", display_blockers(&snapshot.blockers));
    let probability_line = if validated {
        "概率状态：未来 OOS 已验证 · 非实盘指令"
    } else {
        "概率状态：研究概率 · 非实盘指令"
    };
    [
        internal_line,
        status_line,
        poly_line,
        model_line,
        data_line,
        blocker_line,
        probability_line.to_string(),
    ]
    .join("\n")
}

pub async fn run_ten_minute_m0_probability_monitor(
    config: TenMinuteM0ProbabilityConfig,
    once: bool,
    interval_ms: u64,
) -> anyhow::Result<()> {
    anyhow::ensure!(interval_ms > 0, "M0 monitor interval must be positive");
    let runtime_path = std::path::PathBuf::from(config.runtime_state_path);
    loop {
        println!(
            "{}",
            format_m0_runtime_file(&runtime_path, Utc::now().timestamp_millis())
        );
        if once {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(interval_ms)).await;
    }
}

fn format_clock(timestamp_ms: i64) -> String {
    Local
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|time| time.format("%H:%M").to_string())
        .unwrap_or_else(|| "--:--".to_string())
}

fn display_blockers(blockers: &[String]) -> String {
    if blockers.is_empty() {
        "无".to_string()
    } else {
        blockers.join("；")
    }
}

fn short_protocol(protocol: &str) -> &str {
    protocol.get(..protocol.len().min(19)).unwrap_or(protocol)
}
