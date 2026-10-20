//! Grouped, event-weighted all-stage model; separate from the frozen V1 model.
use crate::trade_wall_comparison::{features, Row};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use trading_core::probability_metrics::binary_log_loss;

#[derive(Serialize, Deserialize)]
pub(crate) enum WeightedNode {
    Leaf {
        probability: f64,
    },
    Split {
        feature: usize,
        threshold: f64,
        left: Box<WeightedNode>,
        right: Box<WeightedNode>,
    },
}
impl WeightedNode {
    pub(crate) fn fit(
        x: &[Vec<f64>],
        y: &[bool],
        w: &[f64],
        depth: usize,
        min_weight: f64,
    ) -> Result<Self> {
        ensure!(
            !x.is_empty()
                && x.len() == y.len()
                && x.len() == w.len()
                && !x[0].is_empty()
                && (1..=6).contains(&depth)
                && min_weight.is_finite()
                && min_weight > 0.0
                && x.iter()
                    .all(|v| v.len() == x[0].len() && v.iter().all(|n| n.is_finite()))
                && w.iter().all(|n| n.is_finite() && *n > 0.0),
            "invalid weighted tree input"
        );
        Ok(Self::node(
            x,
            y,
            w,
            &(0..x.len()).collect::<Vec<_>>(),
            depth,
            min_weight,
        ))
    }
    fn node(
        x: &[Vec<f64>],
        y: &[bool],
        w: &[f64],
        ids: &[usize],
        depth: usize,
        min_weight: f64,
    ) -> Self {
        let total = ids.iter().map(|&i| w[i]).sum::<f64>();
        let up = ids.iter().filter(|&&i| y[i]).map(|&i| w[i]).sum::<f64>();
        let leaf = || Self::Leaf {
            probability: (up + 2.0) / (total + 4.0),
        };
        if depth == 0 || total < 2.0 * min_weight || up <= 1e-12 || total - up <= 1e-12 {
            return leaf();
        }
        let impurity = |a: f64, b: f64| {
            let p = (a / b).clamp(0.0, 1.0);
            2.0 * p * (1.0 - p)
        };
        let parent = impurity(up, total);
        let mut best: Option<(f64, usize, f64)> = None;
        for feature in 0..x[0].len() {
            let mut sorted = ids.to_vec();
            sorted.sort_by(|&a, &b| x[a][feature].total_cmp(&x[b][feature]).then(a.cmp(&b)));
            let mut left_weight = 0.0;
            let mut left_up = 0.0;
            for at in 1..sorted.len() {
                let i = sorted[at - 1];
                left_weight += w[i];
                if y[i] {
                    left_up += w[i];
                }
                let right_weight = total - left_weight;
                if left_weight + 1e-10 < min_weight
                    || right_weight + 1e-10 < min_weight
                    || x[i][feature] == x[sorted[at]][feature]
                {
                    continue;
                }
                let gain = parent
                    - (left_weight * impurity(left_up, left_weight)
                        + right_weight * impurity(up - left_up, right_weight))
                        / total;
                if gain > best.as_ref().map_or(1e-12, |b| b.0 + 1e-12) {
                    best = Some((
                        gain,
                        feature,
                        x[i][feature] + (x[sorted[at]][feature] - x[i][feature]) / 2.0,
                    ));
                }
            }
        }
        let Some((_, feature, threshold)) = best else {
            return leaf();
        };
        let (left, right): (Vec<_>, Vec<_>) = ids
            .iter()
            .copied()
            .partition(|&i| x[i][feature] <= threshold);
        Self::Split {
            feature,
            threshold,
            left: Box::new(Self::node(x, y, w, &left, depth - 1, min_weight)),
            right: Box::new(Self::node(x, y, w, &right, depth - 1, min_weight)),
        }
    }
    pub(crate) fn predict(&self, x: &[f64]) -> f64 {
        match self {
            Self::Leaf { probability } => *probability,
            Self::Split {
                feature,
                threshold,
                left,
                right,
            } => {
                if x[*feature] <= *threshold {
                    left.predict(x)
                } else {
                    right.predict(x)
                }
            }
        }
    }
}

pub(crate) fn weights(rows: &[Row]) -> Vec<f64> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for r in rows {
        *counts.entry(&r.episode).or_default() += 1;
    }
    rows.iter()
        .map(|r| 1.0 / counts[r.episode.as_str()] as f64)
        .collect()
}
pub(crate) fn split(
    rows: &[Row],
    validation: i64,
    test: i64,
) -> (Vec<Row>, Vec<Row>, Vec<Row>, usize) {
    let mut bounds: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for r in rows {
        let b = bounds.entry(&r.episode).or_insert((r.t, r.target));
        b.0 = b.0.min(r.t);
        b.1 = b.1.max(r.target);
    }
    let mut train_rows = Vec::new();
    let mut val_rows = Vec::new();
    let mut test_rows = Vec::new();
    let mut purged = 0;
    for r in rows {
        let (first, last) = bounds[r.episode.as_str()];
        if first < validation && last < validation {
            train_rows.push(r.clone());
        } else if first >= validation && first < test && last < test {
            val_rows.push(r.clone());
        } else if first >= test {
            test_rows.push(r.clone());
        } else {
            purged += 1;
        }
    }
    (train_rows, val_rows, test_rows, purged)
}

pub(crate) fn episode_count(rows: &[Row]) -> usize {
    rows.iter()
        .map(|r| r.episode.as_str())
        .collect::<BTreeSet<_>>()
        .len()
}
pub(crate) fn stage(r: &Row) -> &str {
    r.id.rsplit(':').next().unwrap_or("UNKNOWN")
}
#[derive(Serialize, Deserialize)]
pub(crate) struct StageForest {
    trees: Vec<WeightedNode>,
}
impl StageForest {
    pub(crate) fn fit(rows: &[Row], model: usize, depth: usize, min_weight: f64) -> Result<Self> {
        let mut groups: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
        for r in rows {
            groups.entry(&r.episode).or_default().push(r);
        }
        ensure!(
            groups.len() as f64 >= min_weight * 2.0,
            "too few weighted episodes"
        );
        let groups: Vec<_> = groups.values().collect();
        let mut trees = Vec::new();
        let mut seed = 0x8a7c_3159_47d2_60e1u64;
        for _ in 0..16 {
            let mut x = Vec::new();
            let mut y = Vec::new();
            let mut w = Vec::new();
            for _ in &groups {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let g = groups[seed as usize % groups.len()];
                for r in g {
                    x.push(features(r, model));
                    y.push(r.up);
                    w.push(1.0 / g.len() as f64);
                }
            }
            trees.push(WeightedNode::fit(&x, &y, &w, depth, min_weight)?);
        }
        Ok(Self { trees })
    }
    pub(crate) fn predict(&self, row: &Row, model: usize) -> Result<f64> {
        let x = features(row, model);
        ensure!(x.iter().all(|n| n.is_finite()), "nonfinite stage input");
        Ok(self.trees.iter().map(|t| t.predict(&x)).sum::<f64>() / self.trees.len() as f64)
    }
}
pub(crate) fn metrics(rows: &[Row], p: &[f64]) -> Result<Value> {
    ensure!(
        !rows.is_empty() && rows.len() == p.len() && p.iter().all(|n| (0.0..=1.0).contains(n)),
        "invalid weighted metrics input"
    );
    let w = weights(rows);
    let total = w.iter().sum::<f64>();
    let mut bins = [(0.0, 0.0, 0.0); 10];
    let mut pairs = Vec::new();
    let mut up = 0.0;
    let mut loss = 0.0;
    let mut brier = 0.0;
    for ((r, &p), &w) in rows.iter().zip(p).zip(&w) {
        let y = f64::from(r.up);
        up += w * y;
        loss += w * binary_log_loss(p, y, 1e-9);
        brier += w * (p - y).powi(2);
        let b = &mut bins[((p * 10.0) as usize).min(9)];
        b.0 += w;
        b.1 += w * p;
        b.2 += w * y;
        pairs.push((p, r.up, w));
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut negative_before = 0.0;
    let mut favorable = 0.0;
    let mut at = 0;
    while at < pairs.len() {
        let mut end = at + 1;
        while end < pairs.len() && pairs[end].0 == pairs[at].0 {
            end += 1;
        }
        let pos = pairs[at..end]
            .iter()
            .filter(|p| p.1)
            .map(|p| p.2)
            .sum::<f64>();
        let neg = pairs[at..end]
            .iter()
            .filter(|p| !p.1)
            .map(|p| p.2)
            .sum::<f64>();
        favorable += pos * (negative_before + neg * 0.5);
        negative_before += neg;
        at = end;
    }
    let auc = (up > 0.0 && total - up > 0.0).then(|| favorable / (up * (total - up)));
    Ok(
        json!({"rows":rows.len(),"episodes":episode_count(rows),"event_weight":total,"up_rate":up/total,
        "log_loss":loss/total,"brier":brier/total,"auc":auc,
        "ece":bins.iter().filter(|b|b.0>0.0).map(|b|(b.1-b.2).abs()).sum::<f64>()/total}),
    )
}

pub(crate) fn stage_metrics(rows: &[Row], p: &[f64]) -> Result<Value> {
    let mut groups: BTreeMap<&str, (Vec<Row>, Vec<f64>)> = BTreeMap::new();
    for (r, &p) in rows.iter().zip(p) {
        let g = groups.entry(stage(r)).or_default();
        g.0.push(r.clone());
        g.1.push(p);
    }
    let mut out = BTreeMap::new();
    for (name, (r, p)) in groups {
        out.insert(name, metrics(&r, &p)?);
    }
    Ok(json!(out))
}
pub(crate) fn paired_uncertainty(
    rows: &[Row],
    candidate: &[f64],
    baseline: &[f64],
) -> Result<Value> {
    ensure!(
        !rows.is_empty() && rows.len() == candidate.len() && rows.len() == baseline.len(),
        "invalid paired input"
    );
    let mut starts: BTreeMap<&str, i64> = BTreeMap::new();
    for r in rows {
        starts
            .entry(&r.episode)
            .and_modify(|t| *t = (*t).min(r.t))
            .or_insert(r.t);
    }
    let weights = weights(rows);
    let mut blocks: BTreeMap<i64, (f64, f64, f64)> = BTreeMap::new();
    for (((r, &a), &b), &w) in rows.iter().zip(candidate).zip(baseline).zip(&weights) {
        ensure!(
            (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b),
            "invalid paired probability"
        );
        let entry = blocks
            .entry(starts[r.episode.as_str()].div_euclid(3_600_000))
            .or_default();
        let y = f64::from(r.up);
        entry.0 += w;
        entry.1 += w * (binary_log_loss(a, y, 1e-9) - binary_log_loss(b, y, 1e-9));
        entry.2 += w * ((a - y).powi(2) - (b - y).powi(2));
    }
    let blocks: Vec<_> = blocks.values().copied().collect();
    if blocks.len() < 8 {
        return Ok(json!({"hour_blocks":blocks.len(),"status":"TOO_FEW_BLOCKS"}));
    }
    let mut seed = 0x651d_32e8_fff1_98b7u64;
    let mut losses = Vec::new();
    let mut briers = Vec::new();
    for _ in 0..1000 {
        let mut w = 0.0;
        let mut loss = 0.0;
        let mut brier = 0.0;
        for _ in &blocks {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let b = blocks[seed as usize % blocks.len()];
            w += b.0;
            loss += b.1;
            brier += b.2;
        }
        losses.push(loss / w);
        briers.push(brier / w);
    }
    losses.sort_by(f64::total_cmp);
    briers.sort_by(f64::total_cmp);
    Ok(
        json!({"status":"EXPLORATORY_WEIGHTED_EPISODE_HOUR_BOOTSTRAP","hour_blocks":blocks.len(),"replicates":1000,
        "delta_sign":"candidate_minus_baseline; negative is better","delta_log_loss_95_percent":[losses[25],losses[974]],
        "delta_brier_95_percent":[briers[25],briers[974]],"caveat":"whole episodes use first-observation hour; longer dependence may remain"}),
    )
}
pub(crate) fn feature_profile(rows: &[Row], names: &[String], model: usize) -> Value {
    let columns = rows.iter().map(|r| features(r, model)).collect::<Vec<_>>();
    json!(names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut values = columns.iter().map(|x| x[i]).collect::<Vec<_>>();
            values.sort_by(f64::total_cmp);
            values.dedup();
            json!({"feature":name,"distinct":values.len(),
        "zero_rows":columns.iter().filter(|x|x[i]==0.0).count(),"rows":rows.len(),
        "minimum":values.first(),"maximum":values.last(),"constant":values.len()==1})
        })
        .collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: &str, episode: &str, t: i64, target: i64) -> Row {
        Row {
            id: id.into(),
            episode: episode.into(),
            t,
            target,
            up: true,
            trade: vec![0.0],
            wall: vec![0.0],
        }
    }

    #[test]
    fn checkpoint_weights_sum_to_one_per_episode() {
        let rows = vec![
            row("a", "long", 1, 2),
            row("b", "long", 2, 3),
            row("c", "short", 4, 5),
        ];
        assert_eq!(weights(&rows), vec![0.5, 0.5, 1.0]);
    }

    #[test]
    fn complete_episodes_are_purged_not_split_and_stages_survive() {
        let rows = vec![
            row("a", "crossing", 10, 500),
            row("b", "crossing", 1100, 1800),
            row("c", "train", 20, 600),
            row("d", "train", 30, 700),
            row("e", "validation", 1200, 1900),
            row("f", "test", 2100, 3000),
        ];
        let (train, val, test, purged) = split(&rows, 1000, 2000);
        assert_eq!(purged, 2);
        assert_eq!(train.len(), 2);
        assert_eq!(val.len(), 1);
        assert_eq!(test.len(), 1);
        assert!(train.iter().all(|r| r.episode == "train"));
        assert!(val.iter().all(|r| r.episode == "validation"));
        assert!(test.iter().all(|r| r.episode == "test"));
    }

    #[test]
    fn weighted_tree_uses_event_support_not_repeated_row_count() {
        let x = vec![vec![0.0], vec![0.0], vec![0.0], vec![1.0]];
        let y = vec![true, true, true, false];
        let w = vec![1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0, 1.0];
        let leaf = WeightedNode::fit(&x, &y, &w, 2, 2.0).unwrap();
        assert!((leaf.predict(&[0.0]) - 0.5).abs() < 1e-12);
        let tree = WeightedNode::fit(&x, &y, &w, 2, 0.9).unwrap();
        assert!(tree.predict(&[0.0]) > tree.predict(&[1.0]));
        assert!(WeightedNode::fit(&x, &y, &[1.0, -1.0, 1.0, 1.0], 2, 0.9).is_err());
    }

    #[test]
    fn weighted_metrics_do_not_count_long_episodes_multiple_times() {
        let mut rows = vec![
            row("a", "long", 1, 2),
            row("b", "long", 2, 3),
            row("c", "long", 3, 4),
            row("d", "short", 5, 6),
        ];
        rows[3].up = false;
        let m = metrics(&rows, &[0.5; 4]).unwrap();
        assert!((m["up_rate"].as_f64().unwrap() - 0.5).abs() < 1e-12);
        assert!((m["log_loss"].as_f64().unwrap() - std::f64::consts::LN_2).abs() < 1e-12);
        assert!((m["auc"].as_f64().unwrap() - 0.5).abs() < 1e-12);
        assert_eq!(m["episodes"], json!(2));
    }

    #[test]
    fn cluster_forest_is_deterministic_and_roundtrips() {
        let rows: Vec<_> = (0..80)
            .flat_map(|i| {
                (0..3).map(move |phase| {
                    let mut r = row(
                        &format!("{i}:{phase}"),
                        &format!("{i}"),
                        i * 1000 + phase,
                        i * 1000 + phase + 10,
                    );
                    r.up = i > 39;
                    r.trade = vec![i as f64];
                    r
                })
            })
            .collect();
        let a = StageForest::fit(&rows, 0, 2, 10.0).unwrap();
        let b = StageForest::fit(&rows, 0, 2, 10.0).unwrap();
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::to_value(&b).unwrap()
        );
        let restored: StageForest =
            serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        assert_eq!(
            a.predict(&rows[0], 0).unwrap(),
            restored.predict(&rows[0], 0).unwrap()
        );
        assert!(a.predict(&rows[0], 0).unwrap() < a.predict(&rows[239], 0).unwrap());
    }
}
