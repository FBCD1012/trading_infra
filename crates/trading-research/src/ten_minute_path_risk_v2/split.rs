use std::collections::BTreeSet;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::PathRiskV2Row;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRiskV2WindowSplit {
    pub training_windows: BTreeSet<i64>,
    pub selection_windows: BTreeSet<i64>,
    pub holdout_windows: BTreeSet<i64>,
    pub embargoed_windows: BTreeSet<i64>,
}

pub fn chronological_v2_window_split(
    rows: &[PathRiskV2Row],
    training_windows: usize,
    selection_windows: usize,
    embargo_windows: usize,
) -> anyhow::Result<PathRiskV2WindowSplit> {
    let windows = rows
        .iter()
        .map(|row| row.window_start_ms)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let required = training_windows + selection_windows + embargo_windows * 2 + 1;
    ensure!(
        windows.len() >= required,
        "Path Risk V2 split requires at least {required} windows"
    );
    ensure!(training_windows > 0, "training split cannot be empty");
    ensure!(selection_windows > 0, "selection split cannot be empty");

    let training_end = training_windows;
    let first_embargo_end = training_end + embargo_windows;
    let selection_end = first_embargo_end + selection_windows;
    let second_embargo_end = selection_end + embargo_windows;
    Ok(PathRiskV2WindowSplit {
        training_windows: windows[..training_end].iter().copied().collect(),
        selection_windows: windows[first_embargo_end..selection_end]
            .iter()
            .copied()
            .collect(),
        holdout_windows: windows[second_embargo_end..].iter().copied().collect(),
        embargoed_windows: windows[training_end..first_embargo_end]
            .iter()
            .chain(&windows[selection_end..second_embargo_end])
            .copied()
            .collect(),
    })
}
