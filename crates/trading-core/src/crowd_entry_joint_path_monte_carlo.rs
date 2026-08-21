use std::{
    collections::{BTreeMap, HashMap},
    time::Instant,
};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::{
    crowd_entry_joint_path::{JointMarketFrameV1, JointPathBlockV1, JointPathFeatureSpecV1},
    crowd_entry_joint_path_model::CrowdEntryJointPathArtifactV1,
    crowd_entry_path_monte_carlo::{
        CrowdPathContextV1, CrowdPathCounts, CrowdPathEstimateV1, CrowdPathTracker,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointPathReadinessV1 {
    Ready,
    InsufficientEffectiveNeighbors,
    InsufficientValidPaths,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct JointPathSimulationConfig {
    pub paths: usize,
    pub horizon_steps: usize,
    pub min_block_steps: usize,
    pub max_block_steps: usize,
    pub max_neighbors: usize,
    pub distance_temperature: f64,
    pub tie_epsilon: f64,
}

impl Default for JointPathSimulationConfig {
    fn default() -> Self {
        Self {
            paths: 20_000,
            horizon_steps: 120,
            min_block_steps: 6,
            max_block_steps: 12,
            max_neighbors: 64,
            distance_temperature: 1.0,
            tie_epsilon: 1e-12,
        }
    }
}

impl JointPathSimulationConfig {
    fn validate(self) -> anyhow::Result<()> {
        ensure!(self.paths > 0, "joint-path paths must be positive");
        ensure!(
            self.horizon_steps > 0,
            "joint-path horizon steps must be positive"
        );
        ensure!(
            self.min_block_steps > 0 && self.min_block_steps <= self.max_block_steps,
            "joint-path block step bounds are invalid"
        );
        ensure!(
            self.max_neighbors > 0,
            "joint-path max neighbors must be positive"
        );
        ensure!(
            self.distance_temperature.is_finite() && self.distance_temperature > 0.0,
            "joint-path distance temperature must be finite and positive"
        );
        ensure!(
            self.tie_epsilon.is_finite() && self.tie_epsilon >= 0.0,
            "joint-path tie epsilon must be finite and non-negative"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathEstimateV1 {
    pub readiness: JointPathReadinessV1,
    pub seed: u64,
    pub requested_paths: usize,
    pub valid_paths: usize,
    pub invalid_paths: usize,
    pub up_paths: usize,
    pub down_paths: usize,
    pub tie_paths: usize,
    pub raw_p_up: Option<f64>,
    pub raw_p_down: Option<f64>,
    #[serde(default)]
    pub crowd_path: Option<CrowdPathEstimateV1>,
    pub effective_neighbor_count: f64,
    pub unique_neighbor_count: usize,
    pub block_selection_counts: BTreeMap<String, usize>,
    pub first_path_block_ids: Vec<String>,
    pub first_path_source_frame_indices: Vec<u64>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Default)]
pub struct JointPathNeighborCacheV1 {
    cache_key: String,
    transitions: HashMap<usize, Vec<WeightedNeighbor>>,
}

impl JointPathNeighborCacheV1 {
    pub fn transition_count(&self) -> usize {
        self.transitions.len()
    }

    fn prepare(
        &mut self,
        artifact: &CrowdEntryJointPathArtifactV1,
        config: JointPathSimulationConfig,
    ) {
        let cache_key = format!(
            "{}:{}:{}:{}:{:016x}",
            artifact.artifact_id,
            config.min_block_steps,
            config.max_block_steps,
            config.max_neighbors,
            config.distance_temperature.to_bits()
        );
        if self.cache_key != cache_key {
            self.cache_key = cache_key;
            self.transitions.clear();
        }
    }
}

pub fn simulate_joint_paths(
    artifact: &CrowdEntryJointPathArtifactV1,
    state: &JointMarketFrameV1,
    config: JointPathSimulationConfig,
    seed: u64,
) -> anyhow::Result<JointPathEstimateV1> {
    simulate_joint_paths_with_path_context(artifact, state, config, seed, None)
}

pub fn simulate_joint_paths_with_path_context(
    artifact: &CrowdEntryJointPathArtifactV1,
    state: &JointMarketFrameV1,
    config: JointPathSimulationConfig,
    seed: u64,
    path_context: Option<CrowdPathContextV1>,
) -> anyhow::Result<JointPathEstimateV1> {
    let mut cache = JointPathNeighborCacheV1::default();
    simulate_joint_paths_internal(artifact, state, config, seed, &mut cache, path_context)
}

pub fn simulate_joint_paths_with_cache(
    artifact: &CrowdEntryJointPathArtifactV1,
    state: &JointMarketFrameV1,
    config: JointPathSimulationConfig,
    seed: u64,
    cache: &mut JointPathNeighborCacheV1,
) -> anyhow::Result<JointPathEstimateV1> {
    simulate_joint_paths_internal(artifact, state, config, seed, cache, None)
}

fn simulate_joint_paths_internal(
    artifact: &CrowdEntryJointPathArtifactV1,
    state: &JointMarketFrameV1,
    config: JointPathSimulationConfig,
    seed: u64,
    cache: &mut JointPathNeighborCacheV1,
    path_context: Option<CrowdPathContextV1>,
) -> anyhow::Result<JointPathEstimateV1> {
    let started_at = Instant::now();
    config.validate()?;
    artifact.validate_structure()?;
    state.validate()?;
    cache.prepare(artifact, config);
    let initial_features = joint_path_feature_values(state, &artifact.feature_spec)?;
    let candidate_blocks = artifact
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| {
            (config.min_block_steps..=config.max_block_steps)
                .contains(&block.steps.len())
                .then_some((index, block))
        })
        .collect::<Vec<_>>();
    let mut selection_counts = candidate_blocks
        .iter()
        .map(|(_, block)| (block.block_id.clone(), 0_usize))
        .collect::<BTreeMap<_, _>>();
    let initial_neighbors = nearest_neighbors(
        &candidate_blocks,
        &initial_features,
        &artifact.feature_spec,
        config,
    );
    let initial_effective_neighbors = effective_sample_size(&initial_neighbors);
    if initial_effective_neighbors < artifact.min_effective_neighbors {
        return Ok(empty_estimate(
            JointPathReadinessV1::InsufficientEffectiveNeighbors,
            seed,
            config.paths,
            initial_effective_neighbors,
            selection_counts,
            started_at,
        ));
    }

    let mut rng = DeterministicRng::new(seed);
    let mut up_paths = 0_usize;
    let mut down_paths = 0_usize;
    let mut tie_paths = 0_usize;
    let mut invalid_paths = 0_usize;
    let mut crowd_path_counts = path_context.map(|_| CrowdPathCounts::default());
    let mut first_path_block_ids = Vec::new();
    let mut first_path_source_frame_indices = Vec::new();
    for path_index in 0..config.paths {
        let mut current_features = initial_features.clone();
        let mut transition_key: Option<usize> = None;
        let mut accumulated_log_return = 0.0;
        let mut previous_path_price = state.mid_price;
        let mut path_tracker =
            path_context.map(|context| CrowdPathTracker::new_activated(context, state.mid_price));
        let mut completed_steps = 0_usize;
        let mut path_valid = true;
        while completed_steps < config.horizon_steps {
            if let Some(key) = transition_key {
                if !cache.transitions.contains_key(&key) {
                    let neighbors = nearest_neighbors(
                        &candidate_blocks,
                        &current_features,
                        &artifact.feature_spec,
                        config,
                    );
                    cache.transitions.insert(key, neighbors);
                }
            }
            let neighbors = transition_key
                .and_then(|key| cache.transitions.get(&key))
                .unwrap_or(&initial_neighbors);
            if effective_sample_size(neighbors) < artifact.min_effective_neighbors {
                path_valid = false;
                break;
            }
            let Some(selected) = sample_neighbor(neighbors, &mut rng) else {
                path_valid = false;
                break;
            };
            let selected_block = &artifact.blocks[selected.block_index];
            *selection_counts
                .entry(selected_block.block_id.clone())
                .or_default() += 1;
            if path_index == 0 {
                first_path_block_ids.push(selected_block.block_id.clone());
            }
            for step in &selected_block.steps {
                if completed_steps >= config.horizon_steps {
                    break;
                }
                accumulated_log_return += step.log_return_5s;
                let current_path_price = state.mid_price * accumulated_log_return.exp();
                if let Some(tracker) = &mut path_tracker {
                    tracker.observe_step(previous_path_price, current_path_price, 0.0, 0.0);
                }
                previous_path_price = current_path_price;
                current_features.clone_from(&step.next_state_features);
                completed_steps += 1;
                if path_index == 0 {
                    first_path_source_frame_indices.push(step.source_frame_index);
                }
            }
            transition_key = Some(selected.block_index);
            if !accumulated_log_return.is_finite() {
                path_valid = false;
                break;
            }
        }
        if !path_valid || completed_steps != config.horizon_steps {
            invalid_paths += 1;
        } else if accumulated_log_return > config.tie_epsilon {
            up_paths += 1;
        } else if accumulated_log_return < -config.tie_epsilon {
            down_paths += 1;
        } else {
            tie_paths += 1;
        }
        if path_valid
            && completed_steps == config.horizon_steps
            && let (Some(tracker), Some(counts)) = (path_tracker, crowd_path_counts.as_mut())
        {
            let (outcome, trace) = tracker.finish(previous_path_price, state.mid_price, 0.0, 0.0);
            counts.record_joint(
                outcome,
                trace.entry_zone_touched,
                trace.primary_flow_activated,
            );
        }
    }
    let valid_paths = up_paths + down_paths + tie_paths;
    let crowd_path = match (crowd_path_counts, path_context) {
        (Some(counts), Some(context)) if valid_paths > 0 => Some(counts.into_estimate(
            context.primary_direction,
            context.entry_zone,
            context.adverse_liquidity_zone,
        )?),
        _ => None,
    };
    let unique_neighbor_count = selection_counts
        .values()
        .filter(|&&count| count > 0)
        .count();
    if valid_paths < artifact.min_valid_paths {
        return Ok(JointPathEstimateV1 {
            readiness: JointPathReadinessV1::InsufficientValidPaths,
            seed,
            requested_paths: config.paths,
            valid_paths,
            invalid_paths,
            up_paths,
            down_paths,
            tie_paths,
            raw_p_up: None,
            raw_p_down: None,
            crowd_path,
            effective_neighbor_count: initial_effective_neighbors,
            unique_neighbor_count,
            block_selection_counts: selection_counts,
            first_path_block_ids,
            first_path_source_frame_indices,
            elapsed_ms: elapsed_ms(started_at),
        });
    }
    let raw_p_up = (up_paths as f64 + 0.5 * tie_paths as f64) / valid_paths as f64;
    Ok(JointPathEstimateV1 {
        readiness: JointPathReadinessV1::Ready,
        seed,
        requested_paths: config.paths,
        valid_paths,
        invalid_paths,
        up_paths,
        down_paths,
        tie_paths,
        raw_p_up: Some(raw_p_up),
        raw_p_down: Some(1.0 - raw_p_up),
        crowd_path,
        effective_neighbor_count: initial_effective_neighbors,
        unique_neighbor_count,
        block_selection_counts: selection_counts,
        first_path_block_ids,
        first_path_source_frame_indices,
        elapsed_ms: elapsed_ms(started_at),
    })
}

#[derive(Debug, Clone)]
struct WeightedNeighbor {
    block_index: usize,
    weight: f64,
}

fn nearest_neighbors(
    blocks: &[(usize, &JointPathBlockV1)],
    state_features: &[f64],
    feature_spec: &JointPathFeatureSpecV1,
    config: JointPathSimulationConfig,
) -> Vec<WeightedNeighbor> {
    let mut distances = blocks
        .iter()
        .map(|(index, block)| {
            (
                *index,
                *block,
                squared_distance(state_features, &block.anchor_features, feature_spec),
            )
        })
        .filter(|(_, _, distance)| distance.is_finite())
        .collect::<Vec<_>>();
    distances.sort_by(
        |(_, left_block, left_distance), (_, right_block, right_distance)| {
            left_distance
                .total_cmp(right_distance)
                .then(left_block.block_id.cmp(&right_block.block_id))
        },
    );
    distances.truncate(config.max_neighbors);
    let Some(minimum_distance) = distances.first().map(|(_, _, distance)| *distance) else {
        return Vec::new();
    };
    let denominator = 2.0 * config.distance_temperature.powi(2);
    distances
        .into_iter()
        .map(|(block_index, _, distance)| WeightedNeighbor {
            block_index,
            weight: (-(distance - minimum_distance) / denominator).exp(),
        })
        .filter(|neighbor| neighbor.weight.is_finite() && neighbor.weight > 0.0)
        .collect()
}

fn squared_distance(left: &[f64], right: &[f64], feature_spec: &JointPathFeatureSpecV1) -> f64 {
    let total_weight = feature_spec.weights.iter().sum::<f64>();
    left.iter()
        .zip(right)
        .zip(&feature_spec.scales)
        .zip(&feature_spec.weights)
        .map(|(((left, right), scale), weight)| weight * ((left - right) / scale).powi(2))
        .sum::<f64>()
        / total_weight
}

fn effective_sample_size(neighbors: &[WeightedNeighbor]) -> f64 {
    let weight_sum = neighbors
        .iter()
        .map(|neighbor| neighbor.weight)
        .sum::<f64>();
    let squared_weight_sum = neighbors
        .iter()
        .map(|neighbor| neighbor.weight.powi(2))
        .sum::<f64>();
    if squared_weight_sum > 0.0 {
        weight_sum.powi(2) / squared_weight_sum
    } else {
        0.0
    }
}

fn sample_neighbor<'a>(
    neighbors: &'a [WeightedNeighbor],
    rng: &mut DeterministicRng,
) -> Option<&'a WeightedNeighbor> {
    let weight_sum = neighbors
        .iter()
        .map(|neighbor| neighbor.weight)
        .sum::<f64>();
    if !weight_sum.is_finite() || weight_sum <= 0.0 {
        return None;
    }
    let mut threshold = rng.uniform() * weight_sum;
    for neighbor in neighbors {
        if threshold < neighbor.weight {
            return Some(neighbor);
        }
        threshold -= neighbor.weight;
    }
    neighbors.last()
}

pub fn joint_path_feature_values(
    state: &JointMarketFrameV1,
    spec: &JointPathFeatureSpecV1,
) -> anyhow::Result<Vec<f64>> {
    spec.names
        .iter()
        .map(|name| frame_feature(state, name))
        .collect()
}

fn frame_feature(state: &JointMarketFrameV1, name: &str) -> anyhow::Result<f64> {
    let value = match name {
        "log_return_5s" => Some(state.log_return_5s),
        "return_10s" => Some(state.return_10s),
        "return_30s" => Some(state.return_30s),
        "return_60s" => Some(state.return_60s),
        "aggressive_buy_qty" => state.aggressive_buy_qty,
        "aggressive_sell_qty" => state.aggressive_sell_qty,
        "trade_qty" => state.trade_qty,
        "cvd_60s" => Some(state.cvd_60s),
        "flow_imbalance" => state.flow_imbalance,
        "flow_decay_score" => Some(state.flow_decay_score),
        "bid_depth_near" => state.bid_depth_near,
        "ask_depth_near" => state.ask_depth_near,
        "depth_pressure" => Some(state.depth_pressure),
        "spread_bps" => state.spread_bps,
        "order_book_age_ms" => Some(state.order_book_age_ms as f64),
        "realized_volatility" => Some(state.realized_volatility),
        "jump_score" => Some(state.jump_score),
        "data_quality" => Some(state.data_quality),
        "bid_pulling_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.bid_pulling_share),
        "ask_pulling_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.ask_pulling_share),
        "bid_refill_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.bid_refill_share),
        "ask_refill_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.ask_refill_share),
        "cancel_to_execute_log_ratio" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.cancel_to_execute_log_ratio),
        "add_to_cancel_log_ratio" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.add_to_cancel_log_ratio),
        "execution_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.execution_share),
        "bid_add_then_cancel_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.bid_add_then_cancel_share),
        "ask_add_then_cancel_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.ask_add_then_cancel_share),
        "bid_cancel_then_refill_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.bid_cancel_then_refill_share),
        "ask_cancel_then_refill_share" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.ask_cancel_then_refill_share),
        "max_churn_score" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.max_churn_score),
        "max_vacuum_score" => state
            .depth_behavior
            .as_ref()
            .map(|value| value.max_vacuum_score),
        "rapid_execution" => state
            .depth_behavior
            .as_ref()
            .map(|value| f64::from(value.rapid_execution)),
        "suspected_spoof_liquidity" => state
            .depth_behavior
            .as_ref()
            .map(|value| f64::from(value.suspected_spoof_liquidity)),
        "open_interest" => state.open_interest,
        "open_interest_change" => state.open_interest_change,
        "liquidation_buy_qty" => state.liquidation_buy_qty,
        "liquidation_sell_qty" => state.liquidation_sell_qty,
        _ => name
            .strip_prefix("flow_state::")
            .map(|expected| f64::from(state.flow_state == expected))
            .or_else(|| {
                name.strip_prefix("cvd_trend::")
                    .map(|expected| f64::from(state.cvd_trend == expected))
            }),
    };
    let value =
        value.ok_or_else(|| anyhow::anyhow!("joint-path feature `{name}` is unavailable"))?;
    ensure!(
        value.is_finite(),
        "joint-path feature `{name}` is not finite"
    );
    Ok(value)
}

fn empty_estimate(
    readiness: JointPathReadinessV1,
    seed: u64,
    requested_paths: usize,
    effective_neighbor_count: f64,
    block_selection_counts: BTreeMap<String, usize>,
    started_at: Instant,
) -> JointPathEstimateV1 {
    JointPathEstimateV1 {
        readiness,
        seed,
        requested_paths,
        valid_paths: 0,
        invalid_paths: 0,
        up_paths: 0,
        down_paths: 0,
        tie_paths: 0,
        raw_p_up: None,
        raw_p_down: None,
        crowd_path: None,
        effective_neighbor_count,
        unique_neighbor_count: 0,
        block_selection_counts,
        first_path_block_ids: Vec::new(),
        first_path_source_frame_indices: Vec::new(),
        elapsed_ms: elapsed_ms(started_at),
    }
}

fn elapsed_ms(started_at: Instant) -> u64 {
    u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
        value ^ (value >> 31)
    }

    fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1_u64 << 53) as f64)
    }
}
