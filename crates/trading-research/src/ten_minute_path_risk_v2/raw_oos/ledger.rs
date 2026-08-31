use super::*;
use anyhow::ensure;
use std::{collections::BTreeMap, fs, path::Path};
use trading_infra::storage::{
    csv::{escape_field, parse_line},
    managed_csv::{AppendDurability, append_preformatted_rows},
};

fn fields(event: &PathRiskV2FutureOosEventV2) -> anyhow::Result<Vec<String>> {
    let p = &event.prediction;
    Ok(vec![
        event.record_id.clone(),
        event.predicted_at_ms.to_string(),
        format!("{:?}", p.phase).to_lowercase(),
        p.window_start_ms.to_string(),
        p.observation_time_ms.to_string(),
        p.target_settlement_ms.to_string(),
        format!("{:?}", p.regime).to_lowercase(),
        serde_json::to_string(p)?,
        event.actionable.to_string(),
    ])
}

pub(super) fn append(output: &Path, events: &[PathRiskV2FutureOosEventV2]) -> anyhow::Result<()> {
    let rows = events
        .iter()
        .map(|event| {
            Ok(fields(event)?
                .iter()
                .map(|v| escape_field(v))
                .collect::<Vec<_>>()
                .join(","))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    append_preformatted_rows(
        output.join(PATH_RISK_V2_RAW_EVENTS_FILE),
        &rows,
        AppendDurability::FileSync,
    )
}

pub(super) fn recover(output: &Path, state: &mut PathRiskV2FutureOosStateV2) -> anyhow::Result<()> {
    let text = fs::read_to_string(output.join(PATH_RISK_V2_RAW_EVENTS_FILE))?;
    ensure!(
        text.ends_with('\n'),
        "Path Risk event ledger contains incomplete tail; retained for audit"
    );
    let mut lines = text.lines();
    ensure!(
        lines.next() == Some(EVENTS_HEADER),
        "Path Risk event ledger header mismatch"
    );
    let mut records = BTreeMap::new();
    for line in lines {
        let row = parse_line(line);
        ensure!(row.len() == 9, "Path Risk event ledger width mismatch");
        let event = PathRiskV2FutureOosEventV2 {
            record_id: row[0].clone(),
            predicted_at_ms: row[1].parse()?,
            prediction: serde_json::from_str(&row[7])?,
            settlement: None,
            actionable: row[8].parse()?,
        };
        let mut expected = fields(&event)?;
        expected[7] = row[7].clone(); // formatting inside valid JSON is not part of scalar identity.
        ensure!(row == expected, "Path Risk event ledger identity mismatch");
        ensure!(
            records.insert(event.record_id.clone(), event).is_none(),
            "duplicate Path Risk event ledger identity"
        );
    }
    for event in &state.events {
        let original = records
            .remove(&event.record_id)
            .ok_or_else(|| anyhow::anyhow!("Path Risk state event missing from ledger"))?;
        ensure!(
            event.prediction == original.prediction
                && event.predicted_at_ms == original.predicted_at_ms
                && event.actionable == original.actionable,
            "Path Risk state/ledger prediction mismatch"
        );
    }
    state.events.extend(records.into_values());
    Ok(())
}
