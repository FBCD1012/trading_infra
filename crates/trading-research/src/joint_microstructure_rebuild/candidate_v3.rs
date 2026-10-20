//! Stateless, label-free V3 projection. Static candidates are not lifecycle walls.
use crate::wall_candidate_replay::CandidatePhaseEvidence;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use trading_core::{
    liquidity_candidates_v3::{
        CandidatePolicyV3, LiquidityCandidateEvidenceV3, LiquidityCandidateV3,
        LiquidityCandidatesSideV3, CANDIDATE_POLICY_V3,
    },
    liquidity_domain::LiquiditySide,
};

pub const FEATURE_PROTOCOL: &str = "joint_candidate_v3_features.v1";

#[derive(Clone, Serialize)]
pub struct Enhancement {
    protocol: String,
    names: Vec<String>,
    model: super::model::Model,
    weight: f64,
}
impl Enhancement {
    pub fn new(names: Vec<String>, model: super::model::Model, weight: f64) -> Result<Self> {
        ensure!(
            !names.is_empty()
                && names
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == names.len()
                && weight.is_finite()
                && (0.0..=1.0).contains(&weight),
            "ENHANCEMENT_CONTRACT"
        );
        super::frozen_wall::validate_tree_model(&serde_json::to_value(&model)?, names.len())?;
        Ok(Self {
            protocol: FEATURE_PROTOCOL.into(),
            names,
            model,
            weight,
        })
    }
    pub fn from_value(v: serde_json::Value) -> Result<Self> {
        ensure!(v["protocol"] == FEATURE_PROTOCOL, "ENHANCEMENT_PROTOCOL");
        Self::new(
            serde_json::from_value(v["names"].clone())?,
            serde_json::from_value(v["model"].clone())?,
            v["weight"].as_f64().context("ENHANCEMENT_WEIGHT")?,
        )
    }
    pub fn predict(&self, original: f64, features: Option<&FeatureVector>) -> Result<f64> {
        ensure!(
            original.is_finite() && (0.0..=1.0).contains(&original),
            "ORIGINAL_PROBABILITY"
        );
        let Some(features) = features else {
            return Ok(original);
        };
        ensure!(
            features.protocol == self.protocol && features.names == self.names,
            "ENHANCEMENT_FEATURE_IDENTITY"
        );
        // Exact identity when independent calibration chooses no enhancement.
        if self.weight == 0. {
            ensure!(
                features.values.len() == self.names.len()
                    && features.values.iter().all(|x| x.is_finite()),
                "ENHANCEMENT_VALUES"
            );
            return Ok(original);
        }
        let p = self.model.predict(&features.values)?;
        let binary = p[0] / (p[0] + p[1]);
        let result = original + self.weight * (binary - original);
        ensure!(
            result.is_finite() && (0.0..=1.0).contains(&result),
            "ENHANCEMENT_PROBABILITY"
        );
        Ok(result)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JointInput {
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub original_probability: f64,
    pub p2: f64,
    pub p3: f64,
    pub path_phase120: [f64; 6],
    pub path: [f64; 9],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FeatureVector {
    pub protocol: String,
    pub names: Vec<String>,
    pub values: Vec<f64>,
}

/// Actual consumer receipts, not reconstructed Tape availability. No invented
/// ingress IDs: the paired ledger retains the API producer identity and book ID.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveCandidatePhase {
    pub cutoff_ms: i64,
    pub generated_at_ms: i64,
    pub received_at_ms: i64,
    pub source_run_id: String,
    pub source_config_hash: String,
    pub evidence: trading_core::liquidity_wall_v2::NearBookEvidenceV1,
}

pub fn project_live(
    input: &JointInput,
    phases: Option<[&LiveCandidatePhase; 2]>,
) -> Result<Option<FeatureVector>> {
    base_features(input)?;
    let Some(phases) = phases else {
        return Ok(None);
    };
    ensure!(
        phases[0].source_run_id == phases[1].source_run_id
            && phases[0].source_config_hash == phases[1].source_config_hash,
        "LIVE_V3_SOURCE_CHANGED"
    );
    for (p, seconds) in phases.iter().zip([120, 180]) {
        ensure!(
            p.cutoff_ms == input.window_start_ms + seconds * 1000
                && !p.source_run_id.is_empty()
                && !p.source_config_hash.is_empty()
                && p.evidence.schema_version == "near_book_evidence.v1"
                && p.evidence.depth_update_id > 0
                && (p.cutoff_ms - 2000..=p.cutoff_ms).contains(&p.evidence.observed_at_ms)
                && p.evidence.observed_at_ms <= p.generated_at_ms
                && p.generated_at_ms <= p.received_at_ms
                && p.received_at_ms <= p.cutoff_ms
                && p.evidence.reference_mid_price.is_finite()
                && p.evidence.reference_mid_price > 0.,
            "LIVE_V3_CLOCK_OR_IDENTITY"
        );
    }
    let a = phases[0]
        .evidence
        .candidate_admission
        .as_ref()
        .context("V3_CANDIDATES_MISSING")?;
    let b = phases[1]
        .evidence
        .candidate_admission
        .as_ref()
        .context("V3_CANDIDATES_MISSING")?;
    let vector = project_facts(
        input,
        [
            (
                a,
                phases[0].evidence.bid.observed_extent_bps,
                phases[0].evidence.ask.observed_extent_bps,
            ),
            (
                b,
                phases[1].evidence.bid.observed_extent_bps,
                phases[1].evidence.ask.observed_extent_bps,
            ),
        ],
    )?;
    Ok(has_candidate(b).then_some(vector))
}

fn has_candidate(c: &LiquidityCandidateEvidenceV3) -> bool {
    [&c.bid, &c.ask]
        .into_iter()
        .flatten()
        .any(|s| s.total_single_levels > 0 || s.total_adjacent_bands > 0)
}

pub fn feature_names() -> Result<Vec<String>> {
    use trading_core::liquidity_candidates_v3::CandidatePeerStatisticsV3;
    let empty = LiquidityCandidateEvidenceV3 {
        schema_version: "liquidity_candidate_evidence.v3".into(),
        policy_version: CANDIDATE_POLICY_V3.into(),
        policy: CandidatePolicyV3::default(),
        peer_statistics: CandidatePeerStatisticsV3 {
            method: "nearest_price_excluding_self_linear_median.v1".into(),
            local_peer_levels: 50,
            minimum_peer_levels: 20,
        },
        bid: Some(Default::default()),
        ask: Some(Default::default()),
        rejections: vec![],
    };
    let input = JointInput {
        window_start_ms: 600000,
        target_ms: 1200000,
        original_probability: 0.5,
        p2: 0.5,
        p3: 0.5,
        path_phase120: [0.; 6],
        path: [0.; 9],
    };
    Ok(project_facts(&input, [(&empty, 0., 0.), (&empty, 0., 0.)])?.names)
}
pub fn base_features(input: &JointInput) -> Result<FeatureVector> {
    ensure!(
        input.window_start_ms > 0
            && input.window_start_ms % 600000 == 0
            && input.window_start_ms.checked_add(600000) == Some(input.target_ms),
        "JOINT_CLOCK"
    );
    ensure!(
        [input.original_probability, input.p2, input.p3]
            .iter()
            .all(|p| p.is_finite() && (0.0..=1.0).contains(p))
            && input.path.iter().all(|x| x.is_finite())
            && input
                .path_phase120
                .iter()
                .all(|x| x.is_finite() && *x >= 0.),
        "JOINT_VALUES"
    );
    let mut names = vec![
        "original_probability".into(),
        "m2_probability".into(),
        "m3_probability".into(),
    ];
    let mut values = vec![input.original_probability, input.p2, input.p3];
    for (name, value) in trading_core::raw_joint_probability::PATH_FIELDS
        .iter()
        .zip(input.path)
    {
        names.push(format!("phase180_{name}"));
        values.push(value);
    }
    for (name, value) in [
        "up_p50", "up_p80", "up_p95", "down_p50", "down_p80", "down_p95",
    ]
    .iter()
    .zip(input.path_phase120)
    {
        names.push(format!("phase120_{name}"));
        values.push(value);
    }
    Ok(FeatureVector {
        protocol: FEATURE_PROTOCOL.into(),
        names,
        values,
    })
}
fn lane(
    prefix: &str,
    side: LiquiditySide,
    items: &[LiquidityCandidateV3],
    total: usize,
    truncated: bool,
    vector: &mut FeatureVector,
) -> Result<()> {
    ensure!(
        total >= items.len() && truncated == (total > items.len()) && items.len() <= 64,
        "CANDIDATE_TRUNCATION"
    );
    ensure!(
        items
            .windows(2)
            .all(|w| w[0].inner_distance_bps <= w[1].inner_distance_bps),
        "CANDIDATE_ORDER"
    );
    for c in items {
        ensure!(
            c.side == side
                && c.notional_usdt.is_finite()
                && c.notional_usdt > 0.
                && c.quantity.is_finite()
                && c.quantity > 0.
                && c.inner_price.is_finite()
                && c.inner_price > 0.
                && c.outer_price.is_finite()
                && c.outer_price > 0.
                && c.inner_distance_bps.is_finite()
                && c.inner_distance_bps >= 0.
                && c.outer_distance_bps.is_finite()
                && c.outer_distance_bps >= c.inner_distance_bps
                && c.outer_distance_bps <= 50.000001
                && c.side_notional_share.is_finite()
                && (0.0..=1.000001).contains(&c.side_notional_share)
                && c.level_count > 0
                && c.local_median_multiple
                    .is_none_or(|v| v.is_finite() && v >= 0.),
            "CANDIDATE_VALUES"
        );
    }
    let nearest = items.first();
    let add = |v: &mut FeatureVector, name: &str, value: f64| {
        v.names.push(format!("{prefix}_{name}"));
        v.values.push(value);
    };
    add(vector, "present", f64::from(total > 0));
    add(vector, "log_total_count", (total as f64).ln_1p());
    add(vector, "truncated", f64::from(truncated));
    add(
        vector,
        "retained_log_notional",
        items.iter().map(|c| c.notional_usdt).sum::<f64>().ln_1p(),
    );
    add(
        vector,
        "nearest_proximity",
        nearest.map_or(0., |c| 1. / (1. + c.inner_distance_bps)),
    );
    add(
        vector,
        "nearest_log_notional",
        nearest.map_or(0., |c| c.notional_usdt.ln_1p()),
    );
    add(
        vector,
        "retained_max_log_notional",
        items
            .iter()
            .map(|c| c.notional_usdt)
            .fold(0., f64::max)
            .ln_1p(),
    );
    add(
        vector,
        "nearest_local_multiple_known",
        f64::from(nearest.is_some_and(|c| c.local_median_multiple.is_some())),
    );
    add(
        vector,
        "nearest_log_local_multiple",
        nearest
            .and_then(|c| c.local_median_multiple)
            .map_or(0., f64::ln_1p),
    );
    add(
        vector,
        "retained_near1bps_log_notional",
        items
            .iter()
            .filter(|c| c.inner_distance_bps <= 1.)
            .map(|c| c.notional_usdt)
            .sum::<f64>()
            .ln_1p(),
    );
    add(
        vector,
        "retained_near5bps_log_notional",
        items
            .iter()
            .filter(|c| c.inner_distance_bps <= 5.)
            .map(|c| c.notional_usdt)
            .sum::<f64>()
            .ln_1p(),
    );
    Ok(())
}
fn side(
    prefix: &str,
    kind: LiquiditySide,
    s: &LiquidityCandidatesSideV3,
    vector: &mut FeatureVector,
) -> Result<()> {
    lane(
        &format!("{prefix}_single"),
        kind,
        &s.single_levels,
        s.total_single_levels,
        s.single_levels_truncated,
        vector,
    )?;
    lane(
        &format!("{prefix}_band"),
        kind,
        &s.adjacent_bands,
        s.total_adjacent_bands,
        s.adjacent_bands_truncated,
        vector,
    )
}
pub fn project(
    input: &JointInput,
    phases: Option<[&CandidatePhaseEvidence; 2]>,
) -> Result<Option<FeatureVector>> {
    base_features(input)?;
    let Some(phases) = phases else {
        return Ok(None);
    };
    for (p, phase) in phases.iter().zip([120, 180]) {
        ensure!(
            p.cutoff_ms == input.window_start_ms + phase * 1000
                && (p.cutoff_ms - 2000..=p.cutoff_ms).contains(&p.observed_at_ms)
                && p.tape_metadata_at_ms <= p.cutoff_ms
                && p.prerequisite_receipt_bound_ms <= p.cutoff_ms
                && p.prerequisite_receipt_bound_ms >= p.observed_at_ms.max(p.tape_metadata_at_ms)
                && p.ingress_sequence >= p.snapshot_ingress_sequence
                && p.snapshot_ingress_sequence > 0
                && p.mid_price.is_finite()
                && p.mid_price > 0.,
            "WALL_CLOCK_OR_IDENTITY"
        );
    }
    let vector = project_facts(
        input,
        phases.map(|p| {
            (
                &p.candidates,
                p.bid_observed_extent_bps,
                p.ask_observed_extent_bps,
            )
        }),
    )?;
    Ok(has_candidate(&phases[1].candidates).then_some(vector))
}

fn project_facts(
    input: &JointInput,
    phases: [(&LiquidityCandidateEvidenceV3, f64, f64); 2],
) -> Result<FeatureVector> {
    let mut vector = base_features(input)?;
    let start_width = vector.values.len();
    for ((c, bid_extent, ask_extent), phase) in phases.into_iter().zip([120, 180]) {
        for (side, extent) in [("bid", bid_extent), ("ask", ask_extent)] {
            ensure!(extent.is_finite() && extent >= 0., "OBSERVED_EXTENT");
            vector
                .names
                .push(format!("phase{phase}_{side}_observed_extent_capped50bps"));
            vector.values.push(extent.min(50.));
        }
        ensure!(
            c.schema_version == "liquidity_candidate_evidence.v3"
                && c.policy_version == CANDIDATE_POLICY_V3
                && c.policy == CandidatePolicyV3::default()
                && c.peer_statistics.method == "nearest_price_excluding_self_linear_median.v1"
                && c.peer_statistics.local_peer_levels == 50
                && c.peer_statistics.minimum_peer_levels == 20
                && c.rejections.is_empty(),
            "V3_POLICY_OR_QUALITY"
        );
        side(
            &format!("phase{phase}_bid"),
            LiquiditySide::Below,
            c.bid.as_ref().context("BID_MISSING")?,
            &mut vector,
        )?;
        side(
            &format!("phase{phase}_ask"),
            LiquiditySide::Above,
            c.ask.as_ref().context("ASK_MISSING")?,
            &mut vector,
        )?;
    }
    // Lane summaries overlap economically; never sum single and band lanes.
    // Differences do not assert tracking of an individual wall across phases.
    let width = (vector.values.len() - start_width) / 2;
    for i in 0..width {
        vector.names.push(format!(
            "phase_change_{}",
            vector.names[start_width + i].trim_start_matches("phase120_")
        ));
        vector
            .values
            .push(vector.values[start_width + width + i] - vector.values[start_width + i]);
    }
    ensure!(
        vector.values.iter().all(|x| x.is_finite()),
        "NONFINITE_FEATURE"
    );
    Ok(vector)
}
