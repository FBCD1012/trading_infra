use crate::ten_minute_m0_probability::M0CandidateAudit;
use trading_core::ten_minute_m0_model::M0CandidateFamily;

pub fn format_m0_candidate_audits(channel: &str, audits: &[M0CandidateAudit]) -> String {
    audits
        .iter()
        .map(|audit| {
            let metrics = &audit.selection_metrics;
            format!(
                "[M0候选:{channel}] {} · width={} · OOF={} · slope={} · Brier={}（常数={} / 结构={}） · LogLoss={}（常数={} / 结构={}） · {}",
                match audit.family {
                    M0CandidateFamily::CoreLinear => "core_linear",
                    M0CandidateFamily::AllLinear => "all_linear",
                    M0CandidateFamily::FullGam => "full_gam",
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
