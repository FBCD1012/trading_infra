use super::{EdgeBaselineReport, WindowedEdgeBaselineReport};
use trading_core::event_contract::{SETTLEMENT_HORIZON_SECS, STANDARD_WIN_R};

pub fn format_edge_baseline_report(report: &EdgeBaselineReport, top: usize) -> String {
    let mut output = String::new();
    output.push_str(&format!(
        "盘口条件 Edge 报表 | horizon={}s | payout={:.2}R | 输入={} | v3={} v2={} legacy={} 排除不完整上下文={} | 评估={} | 事件簇={} | min_samples={} | cluster_gap={}s\n",
        SETTLEMENT_HORIZON_SECS,
        STANDARD_WIN_R,
        report.input_rows,
        report.v3_rows,
        report.v2_rows,
        report.legacy_rows,
        report.excluded_incomplete_context_rows,
        report.evaluated_rows,
        report.clustered_rows,
        report.config.min_samples,
        report.config.cluster_gap_sec
    ));
    output.push_str("排序=按 edge_vs_baseline 从高到低；edge=条件EV-同小时市场基准EV\n");
    if report.groups.is_empty() {
        output.push_str("没有满足样本门槛的组合。\n");
        return output;
    }
    for group in report.groups.iter().take(top) {
        output.push_str(&format!(
            "{} | {} | {} | VP={} session={} vol={} latency={} | {:?}->{:<4} | raw={} 事件簇={} blocks={} | win={:.1}% | 条件EV={:+.3}R | 基准EV={:+.3}R | edge={:+.3}R | 95%CI=[{:+.3},{:+.3}] | 正窗={}/{}({:.1}%) | stable={} | bps={:+.2}/{:+.2}\n",
            group.flow_state,
            group.cvd_trend,
            group.depth_pressure,
            group.vp_10m_position,
            group.market_session,
            group.volatility_bucket,
            group.latency_bucket,
            group.trade_side,
            group.actual_side,
            group.raw_samples,
            group.samples,
            group.distinct_10m_blocks,
            group.win_rate * 100.0,
            group.condition_ev_r,
            group.baseline_ev_r,
            group.edge_vs_baseline_r,
            group.edge_ci_lower_r,
            group.edge_ci_upper_r,
            group.positive_edge_windows,
            group.two_hour_windows,
            group.positive_edge_window_ratio * 100.0,
            group.stable_candidate,
            group.condition_mean_bps,
            group.baseline_mean_bps
        ));
    }
    output
}

pub fn format_windowed_edge_baseline_reports(
    reports: &[WindowedEdgeBaselineReport],
    top: usize,
) -> String {
    let mut output = String::new();
    output.push_str(&format!(
        "盘口条件窗口 Edge 报表 | windows={}\n",
        reports.len()
    ));
    if reports.is_empty() {
        output.push_str("没有可用窗口。\n");
        return output;
    }
    for window in reports {
        output.push_str(&format!(
            "\n[{} -> {}] 输入={} | 评估={}\n",
            window.window_start,
            window.window_end,
            window.report.input_rows,
            window.report.evaluated_rows
        ));
        if window.report.groups.is_empty() {
            output.push_str("没有满足样本门槛的组合。\n");
            continue;
        }
        for group in window.report.groups.iter().take(top) {
            output.push_str(&format!(
                "{} | {} | {} | {:?}->{:<4} | n={} | 条件EV={:+.3}R | 基准EV={:+.3}R | edge={:+.3}R\n",
                group.flow_state,
                group.cvd_trend,
                group.depth_pressure,
                group.trade_side,
                group.actual_side,
                group.samples,
                group.condition_ev_r,
                group.baseline_ev_r,
                group.edge_vs_baseline_r
            ));
        }
    }
    output
}
