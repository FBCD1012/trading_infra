use anyhow::{Result, ensure};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Split {
    pub train: Vec<usize>,
    pub tuning: Vec<usize>,
    pub calibration: Vec<usize>,
    pub test: Vec<usize>,
    pub purged: Vec<usize>,
}
/// One row per window; fixed preregistered 60/15/10/15 chronological blocks.
/// Purge equality too: the next window's T0 input must follow prior labels.
pub fn chronological(starts: &[i64], targets: &[i64]) -> Result<Split> {
    ensure!(
        starts.len() >= 40 && starts.len() == targets.len(),
        "INSUFFICIENT_OR_MISMATCHED_ROWS"
    );
    ensure!(
        starts.windows(2).all(|w| w[0] < w[1]),
        "DUPLICATE_OR_UNORDERED_WINDOWS"
    );
    ensure!(
        starts
            .iter()
            .zip(targets)
            .all(|(s, t)| s.checked_add(600000) == Some(*t)),
        "NOT_FIXED_T0_600_TARGET"
    );
    let n = starts.len();
    let boundaries = [0, n * 60 / 100, n * 75 / 100, n * 85 / 100, n];
    let mut blocks = vec![];
    let mut purged = vec![];
    for k in 0..4 {
        let mut ids = vec![];
        for (i, target) in targets
            .iter()
            .enumerate()
            .take(boundaries[k + 1])
            .skip(boundaries[k])
        {
            if k < 3 && *target >= starts[boundaries[k + 1]] {
                purged.push(i);
            } else {
                ids.push(i);
            }
        }
        ensure!(!ids.is_empty(), "EMPTY_PURGED_SPLIT");
        blocks.push(ids);
    }
    let mut b = blocks.into_iter();
    Ok(Split {
        train: b.next().unwrap(),
        tuning: b.next().unwrap(),
        calibration: b.next().unwrap(),
        test: b.next().unwrap(),
        purged,
    })
}
pub type DailyFolds = (Vec<(i64, Split)>, Vec<serde_json::Value>);
pub fn daily(starts: &[i64], targets: &[i64]) -> Result<DailyFolds> {
    // Reuse the strict fixed-window identity/order checks.
    chronological(starts, targets)?;
    let days = starts
        .iter()
        .map(|s| s.div_euclid(86_400_000))
        .collect::<std::collections::BTreeSet<_>>();
    let mut folds = vec![];
    let mut skipped = vec![];
    for &day in &days {
        let mut blocks = [vec![], vec![], vec![], vec![]];
        let mut purged = vec![];
        for (i, &s) in starts.iter().enumerate() {
            let d = s.div_euclid(86_400_000);
            if d > day {
                continue;
            }
            let k = if d < day - 2 {
                0
            } else if d == day - 2 {
                1
            } else if d == day - 1 {
                2
            } else {
                3
            };
            if k < 3 && targets[i] >= (day - 2 + k as i64) * 86_400_000 {
                purged.push(i);
            } else {
                blocks[k].push(i);
            }
        }
        let counts = blocks.each_ref().map(|b| b.len());
        let training_days = blocks[0]
            .iter()
            .map(|&i| starts[i].div_euclid(86_400_000))
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        if counts
            .iter()
            .zip([120, 40, 30, 20])
            .any(|(&n, min)| n < min)
            || training_days < 3
        {
            skipped.push(serde_json::json!({"utc_day":day,"counts":counts,"training_days":training_days,"reason":"INSUFFICIENT_CALENDAR_BLOCK"}));
            continue;
        }
        let [train, tuning, calibration, test] = blocks;
        folds.push((
            day,
            Split {
                train,
                tuning,
                calibration,
                test,
                purged,
            },
        ));
    }
    Ok((folds, skipped))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn daily_folds_are_causal_and_skip_inadequate_dates() {
        let starts = (0..8)
            .flat_map(|d| (0..60).map(move |i| d * 86_400_000 + i * 600_000))
            .collect::<Vec<_>>();
        let targets = starts.iter().map(|s| s + 600_000).collect::<Vec<_>>();
        let (folds, skipped) = daily(&starts, &targets).unwrap();
        assert_eq!(folds.len(), 3);
        assert_eq!(skipped.len(), 5);
        let mut seen = std::collections::BTreeSet::new();
        for (day, split) in folds {
            assert!(
                split
                    .test
                    .iter()
                    .all(|&i| starts[i] / 86_400_000 == day && seen.insert(i))
            );
            assert!(
                split
                    .tuning
                    .iter()
                    .all(|&i| starts[i] / 86_400_000 == day - 2)
            );
            assert!(
                split
                    .calibration
                    .iter()
                    .all(|&i| starts[i] / 86_400_000 == day - 1)
            );
            for (a, b) in [
                (&split.train, &split.tuning),
                (&split.tuning, &split.calibration),
                (&split.calibration, &split.test),
            ] {
                assert!(targets[*a.last().unwrap()] < starts[b[0]]);
            }
        }
    }
    #[test]
    fn daily_rejects_duplicates_and_purges_midnight_labels() {
        let starts = (0..8 * 144).map(|i| i * 600_000).collect::<Vec<_>>();
        let targets = starts.iter().map(|s| s + 600_000).collect::<Vec<_>>();
        let (folds, _) = daily(&starts, &targets).unwrap();
        assert!(folds.iter().all(|(_, s)| s.purged.len() == 3));
        let mut bad = starts.clone();
        bad[1] = bad[0];
        assert!(daily(&bad, &targets).is_err());
    }
    #[test]
    fn chronological_blocks_purge_overlapping_labels() {
        let starts = (0..100).map(|i| i * 600000).collect::<Vec<_>>();
        let targets = starts.iter().map(|t| t + 600000).collect::<Vec<_>>();
        let s = chronological(&starts, &targets).unwrap();
        assert_eq!(s.test.len(), 15);
        assert_eq!(s.purged.len(), 3);
        for (a, b) in [
            (&s.train, &s.tuning),
            (&s.tuning, &s.calibration),
            (&s.calibration, &s.test),
        ] {
            assert!(targets[*a.last().unwrap()] < starts[b[0]]);
        }
        let mut used = s.train;
        used.extend(s.tuning);
        used.extend(s.calibration);
        used.extend(s.test);
        used.extend(s.purged);
        used.sort();
        assert_eq!(used, (0..100).collect::<Vec<_>>());
    }
    #[test]
    fn duplicate_windows_wrong_targets_and_short_runs_fail_closed() {
        assert!(chronological(&[0, 0], &[600000, 600000]).is_err());
        let starts = (0..100).map(|i| i * 600000).collect::<Vec<_>>();
        assert!(chronological(&starts, &starts).is_err());
        assert!(chronological(&[0], &[600000]).is_err());
    }
}
