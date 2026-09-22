//! Terminal presentation only; path quantiles are not terminal direction odds.
use crate::raw_path_live::PathPrediction;
fn timestamp(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "不可用".into())
}
pub fn prediction_card(p: &PathPrediction) -> String {
    format!(
        "【BTCUSDT｜新版路径模型｜第{}分钟】\n窗口：{} → {}｜剩余{}分钟\n预测基准价：{:.2}（第{}分钟价格）\n剩余上冲：P50 +{:.2}bps｜P80 +{:.2}bps｜P95 +{:.2}bps\n剩余下探：P50 -{:.2}bps｜P80 -{:.2}bps｜P95 -{:.2}bps\n模型：{}｜未校准｜仅供研究｜NO TRADE\n分位数是剩余最大幅度预测，不代表终点涨跌；P95不保证实际95%覆盖",
        p.phase_seconds / 60,
        timestamp(p.window_start_ms),
        timestamp(p.target_settlement_ms),
        (600 - p.phase_seconds) / 60,
        p.reference_price,
        p.phase_seconds / 60,
        p.up_bps[0],
        p.up_bps[1],
        p.up_bps[2],
        p.down_bps[0],
        p.down_bps[1],
        p.down_bps[2],
        &p.model_sha256[..p.model_sha256.len().min(12)]
    )
}
pub fn status_line(status: &str) -> String {
    match status {
        "WAITING_NEXT_WINDOW" => "[等待] 下一个完整十分钟窗口｜第2、3分钟分别输出路径预测".into(),
        "OBSERVING_PREFIX" => "[推理准备] 累积本窗口在线特征｜等待第2、3分钟".into(),
        "PREDICTED_WAITING_NEXT_WINDOW" => "[完成] 本窗口两个路径预测已输出｜等待下个窗口".into(),
        _ => format!("[受限] {status}｜本窗口不补算，已输出预测不改写"),
    }
}
