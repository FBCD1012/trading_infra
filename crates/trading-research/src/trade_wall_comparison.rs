//! Offline, matched-population trade / wall / combined model experiment.
use crate::historical_tree_fusion::TreeNode;
use crate::trade_wall_stages::{self as stages, StageForest};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use trading_core::probability_metrics::{binary_log_loss, optional_binary_auc};
use trading_infra::storage::atomic_json;

const TRADE_KEYS: &[&str] = &[
    "continuing_pressure_quote",
    "continuing_aligned_displacement_bps",
    "reclaim_bps",
    "extreme_penetration_bps",
    "outside_extreme_duration_ms",
    "outside_extreme_quote",
    "post_retest_reclaim_bps",
];
const ATTACK_KEYS: &[&str] = &[
    "trade_count",
    "aggressive_quote",
    "aligned_displacement_bps",
    "path_length_bps",
];
// Deliberately excludes net_pressure_share, attack_quantity, displacement and
// response_efficiency: B must not covertly become another trade model.
const WALL_KEYS: &[&str] = &[
    "visible_wall_count",
    "confirmed_wall_count",
    "absorbing_wall_count",
    "iceberg_wall_count",
    "suspected_spoof_count",
    "current_distance_bps",
    "peak_notional_usdt",
    "history_ms",
    "approach_bps",
    "quantity_change_ratio",
    "retreat_elasticity_per_bps",
    "wall_price_move_bps",
    "relative_distance_change_bps",
    "moved_count_delta",
    "execution_ratio",
    "cancellation_ratio",
    "refill_ratio",
    "refill_cycle_evidence_min",
    "refill_resilience",
];

fn number(v: &Value, key: &str) -> Result<f64> {
    v[key]
        .as_f64()
        .filter(|x| x.is_finite())
        .with_context(|| format!("missing/nonfinite {key}"))
}
fn clock(v: &Value, key: &str) -> Result<i64> {
    v[key]
        .as_i64()
        .with_context(|| format!("missing clock {key}"))
}
fn empty_reasons(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.is_empty())
}

fn wall_features(v: &Value, t: i64) -> Result<Vec<f64>> {
    ensure!(
        v["schema_version"] == "dynamic_wall_frame.v1"
            && clock(v, "cutoff_ms")? == t
            && (0..=2000).contains(&(t - clock(v, "latest_snapshot_ms")?))
            && empty_reasons(&v["quality_reasons"]),
        "wall unavailable/noncausal"
    );
    let mut x = vec![
        number(v, "bid_vacuum_count")?,
        number(v, "ask_vacuum_count")?,
    ];
    for side in ["bid", "ask"] {
        let w = v.get(side).context("wall side absent from schema")?;
        ensure!(w.is_null() || w.is_object(), "missing wall side");
        x.push(f64::from(!w.is_null()));
        for key in WALL_KEYS {
            x.push(if w.is_null() { 0.0 } else { number(w, key)? });
        }
        // Null latency is unknown, never silently interpreted as instant refill.
        let latency = w["refill_latency_upper_bound_ms"].as_f64();
        ensure!(
            latency.is_none_or(|x| x.is_finite() && x >= 0.0),
            "invalid refill latency"
        );
        x.extend([f64::from(latency.is_some()), latency.unwrap_or(0.0)]);
    }
    Ok(x)
}
fn trade_features(v: &Value, t: i64) -> Result<Vec<f64>> {
    let f = &v["transition_facts"];
    ensure!(
        clock(f, "cutoff_ms")? == t
            && clock(f, "latest_event_ms")? <= t
            && f["source_fresh"] == true
            && f["trade_frontier_complete"] == true,
        "trade unavailable/noncausal"
    );
    let sign = match v["recovery_direction"].as_str() {
        Some("UP") => -1.0,
        Some("DOWN") => 1.0,
        _ => anyhow::bail!("unknown attack side"),
    };
    let mut x = vec![sign, number(v, "state_age_ms")?];
    for key in TRADE_KEYS {
        x.push(number(f, key)?);
    }
    for field in ["initial_attack", "second_attack"] {
        let a = &f[field];
        ensure!(a.is_null() || a.is_object(), "missing attack");
        ensure!(
            field != "initial_attack" || !a.is_null(),
            "missing initial attack"
        );
        x.push(f64::from(!a.is_null()));
        if !a.is_null() {
            ensure!(
                clock(a, "started_at_ms")? <= clock(a, "ended_at_ms")?
                    && clock(a, "ended_at_ms")? <= t,
                "future attack"
            );
        }
        for key in ATTACK_KEYS {
            x.push(if a.is_null() { 0.0 } else { number(a, key)? });
        }
    }
    Ok(x)
}
fn valid_label(v: &Value, t: i64) -> bool {
    v["schema_version"] == "failed_retest_settlement.v1"
        && v["actionable"] == false
        && v["observed_at_ms"].as_i64() == Some(t)
        && v["target_ms"].as_i64() == Some(t + 600_000)
        && v["recorded_at_ms"]
            .as_i64()
            .is_some_and(|r| (t + 600_000..=t + 602_000).contains(&r))
        && matches!(v["terminal_direction"].as_str(), Some("UP" | "DOWN"))
}
fn purge_before(target: i64, boundary: i64) -> bool {
    target < boundary
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) episode: String,
    pub(crate) t: i64,
    pub(crate) target: i64,
    pub(crate) up: bool,
    pub(crate) trade: Vec<f64>,
    pub(crate) wall: Vec<f64>,
}
pub(crate) fn features(row: &Row, model: usize) -> Vec<f64> {
    match model {
        0 => row.trade.clone(),
        1 => row.wall.clone(),
        _ => row.trade.iter().chain(&row.wall).copied().collect(),
    }
}
fn snapshot(dir: &Path, name: &str, out: &Path) -> Result<Vec<Value>> {
    let bytes = fs::read(dir.join(name))?;
    // Live files may have an in-flight final line. Freeze only complete lines.
    let end = bytes.iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
    let bytes = &bytes[..end];
    fs::write(out.join(name), bytes)?;
    bytes
        .split(|&b| b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| Ok(serde_json::from_slice(b)?))
        .collect()
}
fn keyed(values: Vec<Value>, key: &str) -> Result<BTreeMap<String, Value>> {
    let mut out = BTreeMap::new();
    for v in values {
        let id = v[key]
            .as_str()
            .context("missing record identity")?
            .to_owned();
        if let Some(old) = out.insert(id, v.clone()) {
            ensure!(old == v, "conflicting duplicate record");
        }
    }
    Ok(out)
}
#[derive(Serialize, Deserialize)]
struct Forest {
    trees: Vec<TreeNode>,
}
#[derive(Serialize)]
#[serde(untagged)]
enum ExperimentForest {
    Prior { probability: f64 },
    First(Forest),
    Stages(StageForest),
    Special(crate::special_signal_models::SignalTree),
}
impl ExperimentForest {
    fn fit(
        rows: &[Row],
        model: usize,
        depth: usize,
        min_leaf: usize,
        all_stages: bool,
    ) -> Result<Self> {
        if all_stages {
            Ok(Self::Stages(StageForest::fit(
                rows,
                model,
                depth,
                min_leaf as f64,
            )?))
        } else {
            Ok(Self::First(Forest::fit(rows, model, depth, min_leaf)?))
        }
    }
    fn predict(&self, row: &Row, model: usize) -> Result<f64> {
        match self {
            Self::Prior { probability } => Ok(*probability),
            Self::First(f) => f.predict(row, model),
            Self::Stages(f) => f.predict(row, model),
            Self::Special(f) => f.predict(row, model),
        }
    }
}
impl Forest {
    fn fit(rows: &[Row], model: usize, depth: usize, min_leaf: usize) -> Result<Self> {
        ensure!(rows.len() >= min_leaf * 2, "training too small");
        let mut seed = 0x8a7c_3159_47d2_60e1u64;
        let mut trees = Vec::new();
        for _ in 0..16 {
            let mut x = Vec::new();
            let mut y = Vec::new();
            for _ in rows {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let r = &rows[seed as usize % rows.len()];
                x.push(features(r, model));
                y.push(r.up);
            }
            trees.push(TreeNode::fit(&x, &y, depth, min_leaf)?);
        }
        Ok(Self { trees })
    }
    fn predict(&self, r: &Row, model: usize) -> Result<f64> {
        let x = features(r, model);
        Ok(self
            .trees
            .iter()
            .map(|t| t.predict(&x))
            .collect::<Result<Vec<_>>>()?
            .iter()
            .sum::<f64>()
            / self.trees.len() as f64)
    }
}
fn metrics(rows: &[Row], p: &[f64]) -> Result<Value> {
    ensure!(
        !rows.is_empty() && rows.len() == p.len(),
        "empty/mismatched scoring set"
    );
    let n = rows.len() as f64;
    let mut bins = [(0usize, 0.0, 0.0); 10];
    for (r, &p) in rows.iter().zip(p) {
        ensure!((0.0..=1.0).contains(&p), "invalid probability");
        let b = &mut bins[((p * 10.0) as usize).min(9)];
        b.0 += 1;
        b.1 += p;
        b.2 += f64::from(r.up);
    }
    Ok(
        json!({"rows":rows.len(),"up_rate":rows.iter().filter(|r|r.up).count() as f64/n,
        "log_loss":rows.iter().zip(p).map(|(r,p)|binary_log_loss(*p,f64::from(r.up),1e-9)).sum::<f64>()/n,
        "brier":rows.iter().zip(p).map(|(r,p)|(p-f64::from(r.up)).powi(2)).sum::<f64>()/n,
        "auc":optional_binary_auc(&rows.iter().zip(p).map(|(r,p)|(*p,f64::from(r.up))).collect::<Vec<_>>()),
        "ece":bins.iter().filter(|b|b.0>0).map(|b|(b.1-b.2).abs()).sum::<f64>()/n}),
    )
}

fn paired_uncertainty(rows: &[Row], candidate: &[f64], baseline: &[f64]) -> Result<Value> {
    ensure!(
        !rows.is_empty() && rows.len() == candidate.len() && rows.len() == baseline.len(),
        "invalid paired scoring input"
    );
    let mut blocks: BTreeMap<i64, (usize, f64, f64)> = BTreeMap::new();
    for ((r, &a), &b) in rows.iter().zip(candidate).zip(baseline) {
        ensure!(
            (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b),
            "invalid paired probability"
        );
        let y = f64::from(r.up);
        let v = blocks.entry(r.t.div_euclid(3_600_000)).or_default();
        v.0 += 1;
        v.1 += binary_log_loss(a, y, 1e-9) - binary_log_loss(b, y, 1e-9);
        v.2 += (a - y).powi(2) - (b - y).powi(2);
    }
    let blocks: Vec<_> = blocks.values().copied().collect();
    if blocks.len() < 8 {
        return Ok(json!({"hour_blocks":blocks.len(),"status":"TOO_FEW_BLOCKS"}));
    }
    let mut seed = 0x651d_32e8_fff1_98b7u64;
    let mut losses = Vec::new();
    let mut briers = Vec::new();
    for _ in 0..1000 {
        let mut n = 0;
        let mut loss = 0.0;
        let mut brier = 0.0;
        for _ in &blocks {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let b = blocks[seed as usize % blocks.len()];
            n += b.0;
            loss += b.1;
            brier += b.2;
        }
        losses.push(loss / n as f64);
        briers.push(brier / n as f64);
    }
    losses.sort_by(f64::total_cmp);
    briers.sort_by(f64::total_cmp);
    Ok(
        json!({"hour_blocks":blocks.len(),"status":"EXPLORATORY_BLOCK_BOOTSTRAP",
        "replicates":1000,"delta_sign":"candidate_minus_baseline; negative is better",
        "delta_log_loss_95_percent":[losses[25],losses[974]],
        "delta_brier_95_percent":[briers[25],briers[974]],
        "caveat":"one-hour block sensitivity estimate; longer-range dependence can remain"}),
    )
}
fn names(model: usize) -> Vec<String> {
    let mut trade = vec!["attack_side".into(), "state_age_ms".into()];
    trade.extend(TRADE_KEYS.iter().map(|s| format!("trade.{s}")));
    for attack in ["initial_attack", "second_attack"] {
        trade.push(format!("{attack}.present"));
        trade.extend(ATTACK_KEYS.iter().map(|s| format!("{attack}.{s}")));
    }
    let mut wall = vec!["bid_vacuum_count".into(), "ask_vacuum_count".into()];
    for side in ["bid", "ask"] {
        wall.push(format!("{side}.present"));
        wall.extend(WALL_KEYS.iter().map(|s| format!("{side}.{s}")));
        wall.extend([
            format!("{side}.refill_latency_known"),
            format!("{side}.refill_latency_ms"),
        ]);
    }
    match model {
        0 => trade,
        1 => wall,
        _ => trade.into_iter().chain(wall).collect(),
    }
}

/// Freeze a live-file prefix and run the approved research-only experiment.
pub fn run(input: &Path, output: &Path) -> Result<()> {
    run_with_reference(input, output, None, false, false)
}

/// Corrected all-stage development audit on the original fixed boundaries.
pub fn run_all_stages(input: &Path, output: &Path, reference_report: &Path) -> Result<()> {
    run_with_reference(input, output, Some(reference_report), false, false)
}

/// New special-signal development model, never promoted into live OOS here.
pub fn run_special_signals(input: &Path, output: &Path) -> Result<()> {
    run_with_reference(input, output, None, true, false)
}

/// Persist trained ensemble candidates even when the validation gate rejects them.
pub fn run_special_signal_ensembles(input: &Path, output: &Path) -> Result<()> {
    run_with_reference(input, output, None, true, true)
}

// No settlement, target or retrospective selection is consulted here.
fn first_joint_nodes(
    checkpoints: &[Value],
    decisions: &BTreeMap<String, Value>,
) -> Result<BTreeSet<String>> {
    let mut first: BTreeMap<String, (i64, String)> = BTreeMap::new();
    for v in checkpoints {
        let id = v["checkpoint_id"]
            .as_str()
            .context("missing checkpoint id")?;
        if decisions
            .get(&format!("checkpoint:{id}"))
            .is_none_or(|d| d["eligibility"] != "QUALIFIED_JOINT")
        {
            continue;
        }
        let episode = v["episode_id"].as_str().context("missing episode")?;
        let node = (clock(v, "observed_at_ms")?, id.to_owned());
        if first.get(episode).is_none_or(|old| &node < old) {
            first.insert(episode.to_owned(), node);
        }
    }
    Ok(first.into_values().map(|(_, id)| id).collect())
}

fn candidate_beats_prior(candidate: f64, incumbent: f64) -> bool {
    candidate.is_finite() && candidate < incumbent
}

fn run_with_reference(
    input: &Path,
    output: &Path,
    reference_report: Option<&Path>,
    special: bool,
    bagged: bool,
) -> Result<()> {
    let all_stages = reference_report.is_some() || special;
    let reference: Option<Value> = reference_report
        .map(|path| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(path)?)?) })
        .transpose()?;
    ensure!(
        !output.exists(),
        "immutable experiment output already exists"
    );
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(output)?;
    let source = output.join("sources");
    fs::create_dir(&source)?;
    let checkpoints = snapshot(input, "checkpoints.jsonl", &source)?;
    let settlements = keyed(
        snapshot(input, "settlements.jsonl", &source)?,
        "checkpoint_id",
    )?;
    let decisions = keyed(
        snapshot(input, "quality_decisions.jsonl", &source)?,
        "decision_id",
    )?;
    let identity: Value = serde_json::from_slice(&fs::read(input.join("identity.json"))?)?;
    atomic_json::write_pretty(&source.join("identity.json"), &identity)?;
    ensure!(
        identity["schema_version"] == "shock_candidate_future_oos.v6"
            && identity["actionable"] == false,
        "invalid source identity"
    );
    let selection: Value =
        serde_json::from_slice(&fs::read(input.join("training_selection_v1.json"))?)?;
    ensure!(
        selection["schema_version"] == "shock_oos_training_selection.v1",
        "invalid selection protocol"
    );
    for key in ["build_sha", "thresholds_sha256", "source_candidate_sha256"] {
        ensure!(
            selection["identity"][key] == identity[key],
            "selection identity mismatch"
        );
    }
    atomic_json::write_pretty(&source.join("training_selection_v1.json"), &selection)?;
    if let Some(r) = &reference {
        ensure!(
            r["schema_version"] == "trade_wall_comparison.v1"
                && r["status"] == "COMPLETE_RESEARCH_ONLY"
                && r["actionable"] == false
                && r["source_identity"] == identity,
            "invalid fixed reference experiment"
        );
        for name in [
            "checkpoints.jsonl",
            "settlements.jsonl",
            "quality_decisions.jsonl",
            "identity.json",
            "training_selection_v1.json",
        ] {
            let hash = format!("{:x}", Sha256::digest(fs::read(source.join(name))?));
            ensure!(
                r["source_sha256"][name].as_str() == Some(hash.as_str()),
                "frozen reference source SHA mismatch"
            );
        }
        atomic_json::write_pretty(&output.join("reference_report.json"), r)?;
    }
    let dispositions = keyed(
        selection["records"]
            .as_array()
            .context("missing selection records")?
            .clone(),
        "checkpoint_id",
    )?;
    let mut rejected: BTreeMap<String, usize> = BTreeMap::new();
    let mut candidates = Vec::new();
    let mut signal_names: Option<(Vec<String>, Vec<String>)> = None;
    let mut recovery_up = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let first_nodes = if special {
        first_joint_nodes(&checkpoints, &decisions)?
    } else {
        BTreeSet::new()
    };
    for v in checkpoints {
        let id = v["checkpoint_id"]
            .as_str()
            .context("missing checkpoint id")?
            .to_owned();
        ensure!(seen.insert(id.clone()), "duplicate checkpoint id");
        let result = (|| -> Result<Row> {
            ensure!(
                v["schema_version"] == "failed_retest_checkpoint.v1"
                    && v["actionable"] == false
                    && empty_reasons(&v["quality_reasons"]),
                "checkpoint quality"
            );
            let d = decisions
                .get(&format!("checkpoint:{id}"))
                .context("missing quality decision")?;
            let selection = dispositions.get(&id).context("missing selection record")?;
            ensure!(
                matches!(
                    selection["disposition"].as_str(),
                    Some("SETTLED_JOINT" | "SETTLED_TRADE_ONLY")
                ),
                "selection excluded"
            );
            ensure!(
                d["build_sha"] == identity["build_sha"]
                    && d["record_id"] == id
                    && d["source_protocol"] == v["schema_version"],
                "quality identity mismatch"
            );
            ensure!(
                matches!(
                    d["eligibility"].as_str(),
                    Some("QUALIFIED_JOINT" | "TRADE_BASELINE_ONLY")
                ),
                "quality rejected"
            );
            if special {
                ensure!(
                    selection["disposition"] == "SETTLED_JOINT"
                        && d["eligibility"] == "QUALIFIED_JOINT",
                    "special signals require joint quality"
                );
            }
            let t = clock(&v, "observed_at_ms")?;
            if special {
                ensure!(
                    d["schema_version"] == "shock_oos_quality_decision.v1"
                        && d["actionable"] == false
                        && empty_reasons(&d["blockers"])
                        && clock(d, "observed_at_ms")? == t,
                    "special quality contract mismatch"
                );
            }
            let s = settlements.get(&id).context("unsettled")?;
            ensure!(valid_label(s, t), "not valid ten-minute binary settlement");
            let episode = v["episode_id"]
                .as_str()
                .context("missing episode")?
                .to_owned();
            ensure!(s["episode_id"] == episode, "settlement identity mismatch");
            let trade = trade_features(&v, t)?;
            let wall = wall_features(&v["dynamic_wall"], t)?;
            let (trade, wall) = if special {
                ensure!(
                    s["checkpoint_state"] == v["state"],
                    "checkpoint state mismatch"
                );
                let is_up = v["recovery_direction"] == "UP";
                let (trade, tn) = crate::special_signal_models::trade_signals(&v)?;
                let (wall, wn) =
                    crate::special_signal_models::wall_signals(&v["dynamic_wall"], is_up)?;
                if let Some(old) = &signal_names {
                    ensure!(old == &(tn.clone(), wn.clone()), "signal contract drift");
                } else {
                    signal_names = Some((tn, wn));
                }
                recovery_up.insert(id.clone(), is_up);
                (trade, wall)
            } else {
                (trade, wall)
            };
            Ok(Row {
                id: id.clone(),
                episode,
                t,
                target: t + 600_000,
                up: if special {
                    s["terminal_direction"] == v["recovery_direction"]
                } else {
                    s["terminal_direction"] == "UP"
                },
                trade,
                wall,
            })
        })();
        match result {
            Ok(r) => candidates.push(r),
            Err(e) => *rejected.entry(e.to_string()).or_default() += 1,
        }
    }
    candidates.sort_by(|a, b| a.t.cmp(&b.t).then(a.id.cmp(&b.id)));
    let mut episodes = BTreeSet::new();
    let mut rows: Vec<_> = candidates
        .into_iter()
        .filter(|r| all_stages || episodes.insert(r.episode.clone()))
        .collect();
    ensure!(
        stages::episode_count(&rows) >= 150,
        "too few common episodes"
    );
    let mut first_seen = BTreeSet::new();
    let split_times: Vec<_> = rows
        .iter()
        .filter(|r| !special || first_seen.insert(r.episode.clone()))
        .map(|r| r.t)
        .collect();
    let validation_start = if let Some(r) = &reference {
        clock(r, "validation_start_ms")?
    } else {
        split_times[split_times.len() * 60 / 100]
    };
    let test_start = if let Some(r) = &reference {
        clock(r, "test_start_ms")?
    } else {
        split_times[split_times.len() * 80 / 100]
    };
    ensure!(validation_start < test_start, "invalid split boundaries");
    let (mut train, mut validation, mut test, purged_rows) = if all_stages {
        stages::split(&rows, validation_start, test_start)
    } else {
        let train: Vec<_> = rows
            .iter()
            .filter(|r| r.t < validation_start && purge_before(r.target, validation_start))
            .cloned()
            .collect();
        let validation: Vec<_> = rows
            .iter()
            .filter(|r| {
                r.t >= validation_start && r.t < test_start && purge_before(r.target, test_start)
            })
            .cloned()
            .collect();
        let test: Vec<_> = rows.iter().filter(|r| r.t >= test_start).cloned().collect();
        let purged = rows.len() - train.len() - validation.len() - test.len();
        (train, validation, test, purged)
    };
    // Preserve the original boundaries and whole-episode purge before sampling.
    // A rejected first label excludes the episode; never replace it with a later node.
    if special {
        for part in [&mut rows, &mut train, &mut validation, &mut test] {
            part.retain(|r| first_nodes.contains(&r.id));
        }
    }
    ensure!(
        validation.len() >= 20 && test.len() >= 20,
        "too few validation/test episodes"
    );
    let trainer_binary_sha256 =
        format!("{:x}", Sha256::digest(fs::read(std::env::current_exe()?)?));
    let feature_names = |model: usize| {
        if let Some((trade, wall)) = &signal_names {
            match model {
                0 => trade.clone(),
                1 => wall.clone(),
                _ => trade.iter().chain(wall).cloned().collect(),
            }
        } else {
            names(model)
        }
    };
    let min_leaf = if special {
        50.max(stages::episode_count(&train) / 20)
    } else {
        25.max(stages::episode_count(&train) / 40)
    };
    let mut report = BTreeMap::new();
    let mut predictions = Vec::new();
    let mut common_predictions: Vec<Vec<f64>> = Vec::new();
    let scoring = |r: &[Row], p: &[f64]| {
        if all_stages {
            stages::metrics(r, p)
        } else {
            metrics(r, p)
        }
    };
    let train_weights = if all_stages {
        stages::weights(&train)
    } else {
        vec![1.0; train.len()]
    };
    let constant = (train
        .iter()
        .zip(&train_weights)
        .filter(|(r, _)| r.up)
        .map(|(_, w)| w)
        .sum::<f64>()
        + 2.0)
        / (train_weights.iter().sum::<f64>() + 4.0);
    report.insert(
        "constant_prior",
        json!({"test":scoring(&test,&vec![constant;test.len()])?}),
    );
    for (model, name) in ["trade_baseline", "wall_only", "trade_plus_wall"]
        .iter()
        .enumerate()
    {
        let prior_metrics = scoring(&validation, &vec![constant; validation.len()])?;
        let prior_loss = prior_metrics["log_loss"]
            .as_f64()
            .context("missing prior loss")?;
        let mut best: Option<(f64, usize, ExperimentForest, Value)> = if special && !bagged {
            Some((
                prior_metrics["log_loss"]
                    .as_f64()
                    .context("missing prior loss")?,
                0,
                ExperimentForest::Prior {
                    probability: constant,
                },
                prior_metrics,
            ))
        } else {
            None
        };
        let mut search = Vec::new();
        for &depth in if special && !bagged {
            &[2, 3][..]
        } else {
            &[2, 3, 4][..]
        } {
            let forest = if bagged {
                ExperimentForest::Stages(StageForest::fit(&train, model, depth, min_leaf as f64)?)
            } else if special {
                ExperimentForest::Special(crate::special_signal_models::SignalTree::fit(
                    &train,
                    model,
                    depth,
                    min_leaf as f64,
                )?)
            } else {
                ExperimentForest::fit(&train, model, depth, min_leaf, all_stages)?
            };
            let p = validation
                .iter()
                .map(|r| forest.predict(r, model))
                .collect::<Result<Vec<_>>>()?;
            let m = scoring(&validation, &p)?;
            let loss = m["log_loss"].as_f64().context("missing loss")?;
            search.push(json!({"depth":depth,"metrics":m}));
            if best
                .as_ref()
                .is_none_or(|b| candidate_beats_prior(loss, b.0))
            {
                best = Some((loss, depth, forest, m));
            }
        }
        let (validation_loss, depth, forest, validation_metrics) = best.context("no candidate")?;
        let validation_beats_prior = candidate_beats_prior(validation_loss, prior_loss);
        let train_p = train
            .iter()
            .map(|r| forest.predict(r, model))
            .collect::<Result<Vec<_>>>()?;
        let p = test
            .iter()
            .map(|r| forest.predict(r, model))
            .collect::<Result<Vec<_>>>()?;
        let terminal_up_test = if special {
            let mut up_rows = test.clone();
            let mut up_p = Vec::with_capacity(p.len());
            for (r, &probability) in up_rows.iter_mut().zip(&p) {
                let direction_up = recovery_up[&r.id];
                r.up = if direction_up { r.up } else { !r.up };
                up_p.push(if direction_up {
                    probability
                } else {
                    1.0 - probability
                });
            }
            let mut m = scoring(&up_rows, &up_p)?;
            let map = m.as_object_mut().context("metrics object")?;
            if let Some(rate) = map.remove("up_rate") {
                map.insert("positive_rate".into(), rate);
            }
            map.insert("positive_class".into(), json!("UP"));
            m
        } else {
            Value::Null
        };
        let mut blocks = Vec::new();
        for (rs, ps) in test
            .chunks(test.len().div_ceil(3))
            .zip(p.chunks(test.len().div_ceil(3)))
        {
            blocks.push(scoring(rs, ps)?);
        }
        let paired_reference = if model == 0 {
            vec![constant; test.len()]
        } else {
            common_predictions[0].clone()
        };
        report.insert(
            name,
            json!({"selected_depth":depth,"selection":if bagged {"TRAINED_BAGGED_TREE_CANDIDATE"}else if special && depth==0 {"NO_SIGNAL_PRIOR"}else{"TREE"},
            "validation_beats_prior":validation_beats_prior,"validation_prior_log_loss":prior_loss,
            "train":scoring(&train,&train_p)?,"min_leaf":min_leaf,"validation":validation_metrics,
            "test":scoring(&test,&p)?,"terminal_up_test":terminal_up_test,"test_time_blocks":blocks,"validation_candidates":search,
            "test_by_stage":if all_stages {stages::stage_metrics(&test,&p)?} else {Value::Null},
            "paired_reference":if model==0 {"constant_prior"} else {"trade_baseline"},
            "paired_uncertainty":if all_stages {stages::paired_uncertainty(&test,&p,&paired_reference)?} else {paired_uncertainty(&test,&p,&paired_reference)?}}),
        );
        common_predictions.push(p.clone());
        atomic_json::write_pretty(
            &output.join(format!("{name}.json")),
            &json!({"schema_version":if bagged {"special_signal_ensemble.v3"}else if special {"special_signal_tree.v2"}else if all_stages {"trade_wall_stage_forest.v2"} else {"trade_wall_forest.v1"}, "trainer_binary_sha256":trainer_binary_sha256,
            "source_identity":identity,"feature_protocol":if special {"special_signal_features.v1"}else{"trade_wall_features.v1"}, "model":name,
            "weighting":if special {"first_causally_qualified_joint_node_per_episode"}else if all_stages {"cluster_bootstrap_equal_episode_weight"} else {"one_row_per_episode"},
            "actionable":false,"target":if special {"RECOVERY_DIRECTION_at_observation_plus_600000_ms"}else{"UP_at_observation_plus_600000_ms"},"features":feature_names(model),
            "selected_depth":depth,"min_leaf_event_weight":min_leaf,
            "validation_beats_prior":validation_beats_prior,"tree_count":if bagged || !special {16}else if depth==0 {0}else{1},
            "trained_through_ms":train.iter().map(|r|r.target).max(),"forest":forest}),
        )?;
        for (r, p) in test.iter().zip(p) {
            predictions.push(if special {
                json!({"model":name,"checkpoint_id":r.id,"episode_id":r.episode,
                "observed_at_ms":r.t,"target_ms":r.target,"actual_recovery":r.up,"p_recovery":p,
                "recovery_direction":if recovery_up[&r.id]{"UP"}else{"DOWN"},
                "p_up":if recovery_up[&r.id]{p}else{1.0-p},"actionable":false})
            } else {
                json!({"model":name,"checkpoint_id":r.id,"episode_id":r.episode,
            "observed_at_ms":r.t,"target_ms":r.target,"actual_up":r.up,"p_up":p})
            });
        }
    }
    let mut hashes = BTreeMap::new();
    for name in [
        "checkpoints.jsonl",
        "settlements.jsonl",
        "quality_decisions.jsonl",
        "identity.json",
        "training_selection_v1.json",
    ] {
        hashes.insert(
            name,
            format!("{:x}", Sha256::digest(fs::read(source.join(name))?)),
        );
    }
    atomic_json::write_pretty(&output.join("dataset.json"), &rows)?;
    atomic_json::write_pretty(&output.join("test_predictions.json"), &predictions)?;
    if bagged {
        atomic_json::write_pretty(
            &output.join("split_manifest.json"),
            &json!({
                "schema_version":"special_signal_split.v1",
                "train":train.iter().map(|r| &r.id).collect::<Vec<_>>(),
                "validation":validation.iter().map(|r| &r.id).collect::<Vec<_>>(),
                "test":test.iter().map(|r| &r.id).collect::<Vec<_>>()
            }),
        )?;
    }
    let mut coverage = BTreeMap::new();
    if all_stages {
        for (name, part) in [
            ("train", &train),
            ("validation", &validation),
            ("test", &test),
        ] {
            let mut state_counts: BTreeMap<&str, usize> = BTreeMap::new();
            for r in part {
                *state_counts.entry(stages::stage(r)).or_default() += 1;
            }
            coverage.insert(name,json!({"states":state_counts,"rows":part.len(),"episodes":stages::episode_count(part),
                "wall_features":stages::feature_profile(part,&feature_names(1),1),"trade_features":stages::feature_profile(part,&feature_names(0),0)}));
        }
        atomic_json::write_pretty(&output.join("feature_coverage.json"), &coverage)?;
    }
    let report = if special {
        crate::special_signal_models::recovery_metrics(json!(report))
    } else {
        json!(report)
    };
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":if bagged {"special_signal_comparison.v3"}else if special {"special_signal_comparison.v2"}else if all_stages {"trade_wall_comparison.v2"} else {"trade_wall_comparison.v1"},
        "status":"COMPLETE_RESEARCH_ONLY","actionable":false,"source_identity":identity,"source_sha256":hashes,
        "trainer_binary_sha256":trainer_binary_sha256,
        "common_episodes":stages::episode_count(&rows),"common_checkpoints":rows.len(),"train_rows":train.len(),"validation_rows":validation.len(),"test_rows":test.len(),
        "train_episodes":stages::episode_count(&train),"validation_episodes":stages::episode_count(&validation),"test_episodes":stages::episode_count(&test),
            "purged_rows":if special {rows.len()-train.len()-validation.len()-test.len()}else{purged_rows},
            "original_all_stage_purged_rows":if special {Some(purged_rows)}else{None},
            "causally_selected_nodes":if special {Some(first_nodes.len())}else{None},"rejections":rejected,
        "evaluation_status":if all_stages {"DEVELOPMENT_REUSED_HOLDOUT_NOT_FUTURE_OOS"} else {"TEMPORAL_HOLDOUT"},
        "validation_start_ms":validation_start,"test_start_ms":test_start,"models":report,
        "label":if special {"recovery direction at node +10m"}else{"UP at node +10m"},
        "calibrated":false,"future_oos":false,
        "limitations":["event-conditioned population, not random market times",if special {"first qualified joint checkpoint chosen before labels; invalid first labels not backfilled; original whole-episode purge"}else if all_stages {"all eligible checkpoints; equal total episode weight"} else {"one earliest eligible checkpoint per episode"},
            "temporal holdout, not new Future OOS","episodes and outcomes can remain correlated within a split",
            if bagged {"16 event-bootstrap trees; validation chooses depth; candidate retained even if validation rejects; no calibration or live promotion"}else if special {"single shallow weighted tree; sparse lifecycle fields audit only; no calibration or live promotion"}else{"fixed seed 16-tree bagging, no calibration, no live promotion"}]}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn first_joint_node_is_chosen_without_settlement_or_file_order() {
        let checkpoints = vec![
            json!({"checkpoint_id":"later","episode_id":"e","observed_at_ms":20}),
            json!({"checkpoint_id":"early","episode_id":"e","observed_at_ms":10}),
            json!({"checkpoint_id":"trade","episode_id":"e","observed_at_ms":5}),
        ];
        let decisions = BTreeMap::from([
            (
                "checkpoint:later".into(),
                json!({"eligibility":"QUALIFIED_JOINT"}),
            ),
            (
                "checkpoint:early".into(),
                json!({"eligibility":"QUALIFIED_JOINT"}),
            ),
            (
                "checkpoint:trade".into(),
                json!({"eligibility":"TRADE_BASELINE_ONLY"}),
            ),
        ]);
        assert_eq!(
            first_joint_nodes(&checkpoints, &decisions).unwrap(),
            BTreeSet::from(["early".into()])
        );
        // Simulate an invalid settlement for the first node: the later valid
        // candidate must not become a replacement observation.
        let ids = first_joint_nodes(&checkpoints, &decisions).unwrap();
        assert!(!ids.contains("later"));
    }

    #[test]
    fn validation_must_allow_no_signal_including_ties() {
        assert!(!candidate_beats_prior(0.71, 0.69));
        assert!(!candidate_beats_prior(0.69, 0.69));
        assert!(!candidate_beats_prior(f64::NAN, 0.69));
        assert!(candidate_beats_prior(0.68, 0.69));
    }

    #[test]
    fn walls_encode_known_absence_and_reject_future_snapshots() {
        let v = json!({"schema_version":"dynamic_wall_frame.v1","cutoff_ms":1000,
            "latest_snapshot_ms":999,"quality_reasons":[],"bid_vacuum_count":2,
            "ask_vacuum_count":3,"bid":null,"ask":null});
        let x = wall_features(&v, 1000).unwrap();
        assert!(x.len() > 2);
        let mut future = v.clone();
        future["latest_snapshot_ms"] = json!(1001);
        assert!(wall_features(&future, 1000).is_err());
    }

    #[test]
    fn missing_side_is_not_a_known_empty_wall() {
        let v = json!({"schema_version":"dynamic_wall_frame.v1","cutoff_ms":1000,
            "latest_snapshot_ms":999,"quality_reasons":[],"bid_vacuum_count":2,
            "ask_vacuum_count":3,"ask":null});
        assert!(wall_features(&v, 1000).is_err());
    }

    #[test]
    fn pure_wall_feature_contract_excludes_trade_signals() {
        let wall = names(1);
        for forbidden in [
            "attack_side",
            "net_pressure_share",
            "aggressive_quote",
            "aligned_displacement_bps",
            "response_efficiency_bps",
        ] {
            assert!(wall.iter().all(|n| !n.contains(forbidden)));
        }
        assert_eq!(
            names(2),
            names(0).into_iter().chain(names(1)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn forest_is_deterministic_and_roundtrips() {
        let rows: Vec<_> = (0..80)
            .map(|i| Row {
                id: format!("{i}"),
                episode: format!("{i}"),
                t: i * 1000,
                target: i * 1000 + 600_000,
                up: i > 39,
                trade: vec![i as f64],
                wall: vec![(i % 7) as f64],
            })
            .collect();
        let a = Forest::fit(&rows, 0, 2, 10).unwrap();
        let b = Forest::fit(&rows, 0, 2, 10).unwrap();
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::to_value(&b).unwrap()
        );
        let restored: Forest = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        assert_eq!(
            a.predict(&rows[0], 0).unwrap(),
            restored.predict(&rows[0], 0).unwrap()
        );
        assert!(a.predict(&rows[0], 0).unwrap() < a.predict(&rows[79], 0).unwrap());
    }

    #[test]
    fn metrics_handle_single_class_and_constant_prediction() {
        let rows: Vec<_> = (0..4)
            .map(|i| Row {
                id: format!("{i}"),
                episode: format!("{i}"),
                t: i,
                target: i + 600_000,
                up: true,
                trade: vec![0.0],
                wall: vec![0.0],
            })
            .collect();
        let m = metrics(&rows, &[0.5; 4]).unwrap();
        assert!((m["log_loss"].as_f64().unwrap() - std::f64::consts::LN_2).abs() < 1e-10);
        assert_eq!(m["brier"], json!(0.25));
        assert!(m["auc"].is_null());
    }

    #[test]
    fn paired_blocks_detect_constant_improvement_and_preserve_pairing() {
        let rows: Vec<_> = (0..24)
            .map(|i| Row {
                id: format!("{i}"),
                episode: format!("{i}"),
                t: i * 3_600_000,
                target: i * 3_600_000 + 600_000,
                up: true,
                trade: vec![0.0],
                wall: vec![0.0],
            })
            .collect();
        let m = paired_uncertainty(&rows, &vec![0.8; 24], &vec![0.5; 24]).unwrap();
        assert_eq!(m["hour_blocks"], json!(24));
        assert!(m["delta_log_loss_95_percent"][1]
            .as_f64()
            .is_some_and(|x| x < 0.0));
        let same = paired_uncertainty(&rows, &vec![0.5; 24], &vec![0.5; 24]).unwrap();
        assert_eq!(same["delta_log_loss_95_percent"], json!([0.0, 0.0]));
    }

    #[test]
    fn five_minute_and_flat_labels_are_not_ten_minute_labels() {
        let mut v = json!({"schema_version":"failed_retest_settlement.v1",
            "observed_at_ms":1000,"target_ms":301000,"terminal_direction":"UP",
            "recorded_at_ms":601001,"actionable":false});
        assert!(!valid_label(&v, 1000));
        v["target_ms"] = json!(601000);
        assert!(valid_label(&v, 1000));
        v["terminal_direction"] = json!("FLAT");
        assert!(!valid_label(&v, 1000));
    }

    #[test]
    fn label_overlap_is_purged() {
        assert!(!purge_before(2000, 2000));
        assert!(!purge_before(2001, 2000));
        assert!(purge_before(1999, 2000));
    }
}
