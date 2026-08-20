use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::{Context, ensure};
use trading_infra::storage::managed_csv::{
    AppendDurability, append_preformatted_rows, initialize_new,
};

use super::{LIVE_EVENT_HEADER, M2_LIVE_EVENTS_FILE, M2LiveEvent, M2LiveLifecycle, split_csv_line};

pub(super) fn append_terminal_events(
    output_dir: &Path,
    events: &[M2LiveEvent],
) -> anyhow::Result<usize> {
    let path = output_dir.join(M2_LIVE_EVENTS_FILE);
    if !path.exists() {
        initialize_new(&path, LIVE_EVENT_HEADER)
            .with_context(|| format!("failed to create {}", path.display()))?;
    }
    let existing = load_terminal_keys(&path)?;
    let mut rows = Vec::new();
    for event in events {
        let terminal = event.settlement.is_some()
            || event.candidates.values().all(|candidate| {
                matches!(
                    candidate.lifecycle,
                    M2LiveLifecycle::Settled | M2LiveLifecycle::NotEvaluable
                )
            });
        if !terminal {
            continue;
        }
        for candidate in event.candidates.values() {
            let key = format!("{}:{}", candidate.candidate.name(), event.event_cluster_id);
            if existing.contains(&key) {
                continue;
            }
            let prediction = candidate.prediction.as_ref();
            let settlement = event.settlement.as_ref();
            rows.push(format!(
                "{},{},{},{},{},{},{},{},{},{},{},{},{},false",
                candidate.candidate.name(),
                prediction.map_or("", |value| value.model_version.as_str()),
                event.event_cluster_id,
                event.window_start_ms,
                candidate.scheduled_observation_ms,
                prediction.map_or_else(String::new, |value| value.predicted_at_ms.to_string()),
                event.target_settlement_ms,
                settlement.map_or_else(String::new, |value| value.settlement_time_ms.to_string()),
                prediction
                    .map_or_else(String::new, |value| format!("{:.12}", value.up_probability)),
                settlement.map_or_else(String::new, |value| {
                    format!("{:?}", value.outcome).to_ascii_uppercase()
                }),
                candidate.result.map_or_else(String::new, |value| {
                    format!("{:?}", value).to_ascii_uppercase()
                }),
                candidate
                    .brier
                    .map_or_else(String::new, |value| format!("{value:.12}")),
                candidate.reason.as_deref().unwrap_or(""),
            ));
        }
    }
    if rows.is_empty() {
        return Ok(0);
    }
    append_preformatted_rows(&path, &rows, AppendDurability::FileSync)
        .with_context(|| format!("failed to append {}", path.display()))?;
    Ok(rows.len())
}

fn load_terminal_keys(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to read M2 live events {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.unwrap_or_default();
    ensure!(
        header == LIVE_EVENT_HEADER,
        "M2 live events header mismatch"
    );
    let mut keys = BTreeSet::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.len() >= 3 {
            keys.insert(format!("{}:{}", fields[0], fields[2]));
        }
    }
    Ok(keys)
}
