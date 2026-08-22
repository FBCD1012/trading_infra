use anyhow::Context;
use serde::{Deserialize, Serialize};

use super::{
    SettlementEvidence, SettlementTraceEvent, SqliteSettlementStore, StoredSettlementResult,
    StoredSettlementTask,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettlementTraceReport {
    pub task: StoredSettlementTask,
    pub evidence: Option<SettlementEvidence>,
    pub result: Option<StoredSettlementResult>,
    pub events: Vec<SettlementTraceEvent>,
}

pub fn load_trace(
    store: &SqliteSettlementStore,
    id: &str,
) -> anyhow::Result<SettlementTraceReport> {
    let events = store.trace(id)?;
    let settlement_id = events
        .first()
        .map(|event| &event.settlement_id)
        .with_context(|| format!("settlement trace `{id}` was not found"))?;
    let task = store
        .task(settlement_id)?
        .context("settlement task for trace disappeared")?;
    let evidence = store.evidence(settlement_id)?;
    let result = store.result(settlement_id)?;
    Ok(SettlementTraceReport {
        task,
        evidence,
        result,
        events,
    })
}

pub fn format_trace(report: &SettlementTraceReport) -> String {
    let task = &report.task;
    let mut lines = vec![
        format!(
            "settlement_id={} trace_id={} lane={} state={}",
            task.settlement_id,
            task.trace_id,
            task.lane.as_str(),
            task.state.as_str()
        ),
        format!(
            "adapter_version={} payload_version={} price_protocol={} target_ts_ms={} max_lag_ms={}",
            task.adapter_version,
            task.payload_version,
            task.price_protocol,
            task.target_ts_ms,
            task.max_lag_ms
        ),
    ];
    if let Some(evidence) = &report.evidence {
        lines.push(format!(
            "evidence aggregate_trade_id={} source={} price={} actual_ts_ms={} lag_ms={} timely={} high_price={} low_price={}",
            evidence.aggregate_trade_id,
            evidence.source,
            evidence.price,
            evidence.actual_ts_ms,
            evidence.lag_ms,
            evidence.timely,
            optional_price(evidence.high_price),
            optional_price(evidence.low_price),
        ));
    }
    if let Some(result) = &report.result {
        lines.push(format!(
            "result version={} created_at_ms={} acknowledged_at_ms={}",
            result.result_version,
            result.created_at_ms,
            result
                .acknowledged_at_ms
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".into())
        ));
    }
    lines.push("timeline:".into());
    lines.extend(report.events.iter().map(|event| {
        format!(
            "#{:04} ts_ms={} event={} {}->{} detail={}",
            event.sequence,
            event.event_ts_ms,
            event.event_type,
            event.from_state.map(|state| state.as_str()).unwrap_or("-"),
            event.to_state.map(|state| state.as_str()).unwrap_or("-"),
            event.detail_json
        )
    }));
    lines.join("\n")
}

fn optional_price(value: Option<f64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".into())
}
