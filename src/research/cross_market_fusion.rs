use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;

use crate::{
    alpha::cross_market_fusion::{
        CROSS_MARKET_FUSION_SCHEMA_VERSION, FrozenCrossMarketFusionModelV1, FrozenFusionValidation,
        FrozenLikelihoodTable, probability_bucket,
    },
    features::poly_two_leg_time::SamplePhase,
};

#[derive(Debug, Clone, PartialEq)]
pub struct CrossMarketFusionTrainingEvent {
    pub event_id: String,
    pub observation_id: String,
    pub phase: SamplePhase,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub timely: bool,
    pub complete: bool,
    pub poly_up_probability: f64,
    pub binance_up_probability: f64,
    pub up_win: bool,
}

#[derive(Debug, Default)]
struct CellCounts {
    up_count: f64,
    down_count: f64,
    events: BTreeSet<String>,
}

pub fn train_cross_market_fusion_model(
    events: &[CrossMarketFusionTrainingEvent],
    protocol_hash: &str,
    probability_boundaries: Vec<f64>,
    dirichlet_strength: f64,
) -> anyhow::Result<FrozenCrossMarketFusionModelV1> {
    ensure!(!protocol_hash.is_empty(), "fusion protocol hash is empty");
    ensure!(
        probability_boundaries
            .iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
            && probability_boundaries
                .windows(2)
                .all(|pair| pair[0] < pair[1]),
        "invalid fusion probability boundaries"
    );
    ensure!(
        dirichlet_strength.is_finite() && dirichlet_strength > 0.0,
        "invalid fusion Dirichlet strength"
    );

    let mut seen = BTreeSet::new();
    let mut cells = BTreeMap::<(SamplePhase, usize, usize), CellCounts>::new();
    let mut group_totals = BTreeMap::<(SamplePhase, usize), (f64, f64)>::new();
    let mut groups = BTreeSet::<(SamplePhase, usize)>::new();
    let mut independent_events = BTreeSet::new();
    let mut trained_through_ms = i64::MIN;

    for event in events {
        if !event.timely
            || !event.complete
            || event.event_id.is_empty()
            || event.observation_id.is_empty()
            || !event.poly_up_probability.is_finite()
            || !event.binance_up_probability.is_finite()
            || !(0.0..=1.0).contains(&event.poly_up_probability)
            || !(0.0..=1.0).contains(&event.binance_up_probability)
            || !seen.insert((event.event_id.clone(), event.phase))
        {
            continue;
        }
        let binance_bucket =
            probability_bucket(event.binance_up_probability, &probability_boundaries);
        let poly_bucket = probability_bucket(event.poly_up_probability, &probability_boundaries);
        let cell = cells
            .entry((event.phase, binance_bucket, poly_bucket))
            .or_default();
        if event.up_win {
            cell.up_count += 1.0;
        } else {
            cell.down_count += 1.0;
        }
        cell.events.insert(event.event_id.clone());
        let totals = group_totals
            .entry((event.phase, binance_bucket))
            .or_default();
        if event.up_win {
            totals.0 += 1.0;
        } else {
            totals.1 += 1.0;
        }
        groups.insert((event.phase, binance_bucket));
        independent_events.insert(event.event_id.clone());
        trained_through_ms = trained_through_ms.max(event.target_markout_ms);
    }

    ensure!(!groups.is_empty(), "no eligible fusion training events");
    let bucket_count = probability_boundaries.len() + 1;
    let prior_per_bucket = 1.0 / bucket_count as f64;
    let mut conditional_likelihood_tables = Vec::new();
    for (phase, binance_bucket) in groups {
        let (up_total, down_total) = group_totals[&(phase, binance_bucket)];
        for poly_bucket in 0..bucket_count {
            let counts = cells.get(&(phase, binance_bucket, poly_bucket));
            let up_count = counts.map_or(0.0, |item| item.up_count);
            let down_count = counts.map_or(0.0, |item| item.down_count);
            conditional_likelihood_tables.push(FrozenLikelihoodTable {
                phase,
                binance_probability_bucket: binance_bucket,
                poly_probability_bucket: poly_bucket,
                up_likelihood: (up_count + dirichlet_strength * prior_per_bucket)
                    / (up_total + dirichlet_strength),
                down_likelihood: (down_count + dirichlet_strength * prior_per_bucket)
                    / (down_total + dirichlet_strength),
                independent_events: counts.map_or(0, |item| item.events.len()),
                effective_samples: up_count + down_count,
            });
        }
    }

    let mut model = FrozenCrossMarketFusionModelV1 {
        schema_version: CROSS_MARKET_FUSION_SCHEMA_VERSION.to_string(),
        model_version: String::new(),
        protocol_hash: protocol_hash.to_string(),
        trained_through_ms,
        probability_boundaries,
        conditional_likelihood_tables,
        dirichlet_strength,
        validation: FrozenFusionValidation {
            independent_events: independent_events.len(),
            brier_score: None,
            log_loss: None,
            drift_blocked: false,
            blockers: vec!["future_validation_required".to_string()],
        },
        shadow_actionable: false,
    };
    let training_ids = events
        .iter()
        .filter(|event| event.timely && event.complete)
        .map(|event| format!("{}:{:?}", event.event_id, event.phase))
        .collect::<BTreeSet<_>>();
    let content = serde_json::to_vec(&(&model, training_ids))?;
    model.model_version = format!("cross-market-fusion-v1-{}", stable_hash_bytes(&content));
    model.validate()?;
    Ok(model)
}

fn stable_hash_bytes(value: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in value {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
