use std::{collections::HashMap, fs, path::Path};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    config::Config,
    liquidity::domain::types::{
        LiquiditySide, LiquiditySource, LiquidityWallSnapshot, NeighborhoodBandProfile,
        StructureLiquidityProfile, SweepRisk, WallPersistenceState,
    },
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
struct WallStateKey {
    symbol: String,
    structure_level_price_key: i64,
    structure_side: LiquiditySide,
    band_bps_key: i64,
    wall_side: LiquiditySide,
    wall_bucket_price_key: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WallStateEntry {
    key: WallStateKey,
    active: bool,
    current_started_at: Option<DateTime<Utc>>,
    last_seen_at: Option<DateTime<Utc>>,
    last_continuous_secs: u64,
    #[serde(default)]
    current_notional_usdt: f64,
    #[serde(default)]
    min_notional_usdt: f64,
    #[serde(default)]
    max_notional_usdt: f64,
    #[serde(default)]
    disappear_count: u32,
    #[serde(default)]
    reappear_count: u32,
    #[serde(default)]
    last_absent_was_short_lived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WallStateFile {
    entries: Vec<WallStateEntry>,
}

#[derive(Debug, Default)]
pub struct WallStateStore {
    entries: HashMap<WallStateKey, WallStateEntry>,
}

#[derive(Debug, Clone, Copy)]
struct WallProfileState {
    persistence_secs: u64,
    persistence_state: WallPersistenceState,
    disappear_count: u32,
    reappear_count: u32,
    current_notional_usdt: f64,
    min_notional_usdt: f64,
    max_notional_usdt: f64,
    refill_ratio: f64,
    recently_disappeared_after_short_life: bool,
}

impl WallStateStore {
    pub fn load(path: &str) -> Self {
        let file = match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<WallStateFile>(&raw) {
                Ok(parsed) => parsed,
                Err(err) => {
                    warn!("failed to parse wall state file at {path}: {err:#}");
                    WallStateFile::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => WallStateFile::default(),
            Err(err) => {
                warn!("failed to read wall state file at {path}: {err:#}");
                WallStateFile::default()
            }
        };

        Self {
            entries: file
                .entries
                .into_iter()
                .map(|entry| (entry.key.clone(), entry))
                .collect(),
        }
    }

    pub fn save(&self, path: &str) -> anyhow::Result<()> {
        let path = Path::new(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create wall state dir {}", parent.display()))?;
        }
        let file = WallStateFile {
            entries: self.entries.values().cloned().collect(),
        };
        let raw = serde_json::to_string_pretty(&file).context("failed to serialize wall state")?;
        fs::write(path, raw)
            .with_context(|| format!("failed to write wall state {}", path.display()))?;
        Ok(())
    }

    pub fn apply_watch(
        &mut self,
        config: &Config,
        symbol: &str,
        profiles: &mut [StructureLiquidityProfile],
        now: DateTime<Utc>,
    ) {
        let current_walls = self.collect_current_walls(symbol, profiles);
        self.mark_missing_as_absent(config, &current_walls, now);
        self.update_profiles(config, symbol, profiles, now, true);
    }

    pub fn apply_snapshot(
        &mut self,
        config: &Config,
        symbol: &str,
        profiles: &mut [StructureLiquidityProfile],
        now: DateTime<Utc>,
    ) {
        self.update_profiles(config, symbol, profiles, now, false);
    }

    fn collect_current_walls(
        &self,
        symbol: &str,
        profiles: &[StructureLiquidityProfile],
    ) -> HashMap<WallStateKey, f64> {
        let mut walls = HashMap::new();
        for profile in profiles {
            for band in &profile.bands {
                if let Some(wall) = profile_wall(profile.level_side, band) {
                    walls.insert(
                        build_key(
                            symbol,
                            profile.level_price,
                            profile.level_side,
                            band.band_bps,
                            wall.side,
                            wall.price,
                        ),
                        wall.notional_usdt,
                    );
                }
            }
        }
        walls
    }

    fn mark_missing_as_absent(
        &mut self,
        config: &Config,
        current_walls: &HashMap<WallStateKey, f64>,
        now: DateTime<Utc>,
    ) {
        for entry in self.entries.values_mut() {
            if current_walls.contains_key(&entry.key) {
                continue;
            }
            if entry.active {
                if let Some(started_at) = entry.current_started_at {
                    entry.last_continuous_secs = (now - started_at).num_seconds().max(0) as u64;
                }
                entry.last_absent_was_short_lived =
                    entry.last_continuous_secs < config.liquidity.spoof_short_lived_secs;
                entry.disappear_count = entry.disappear_count.saturating_add(1);
                entry.active = false;
                entry.last_seen_at = Some(now);
                entry.current_started_at = None;
            } else if let Some(last_seen_at) = entry.last_seen_at {
                if (now - last_seen_at).num_seconds()
                    > config.liquidity.wall_persistence_reset_gap_secs
                {
                    entry.last_continuous_secs = 0;
                }
            }
        }
    }

    fn update_profiles(
        &mut self,
        config: &Config,
        symbol: &str,
        profiles: &mut [StructureLiquidityProfile],
        now: DateTime<Utc>,
        mutate_store: bool,
    ) {
        for profile in profiles {
            let wall_state =
                self.persistence_for_profile(config, symbol, profile, now, mutate_store);
            profile.wall_persistence_secs = wall_state.persistence_secs;
            profile.wall_persistence_state = wall_state.persistence_state;
            profile.wall_disappear_count = wall_state.disappear_count;
            profile.wall_reappear_count = wall_state.reappear_count;
            profile.wall_current_notional_usdt = wall_state.current_notional_usdt;
            profile.wall_min_notional_usdt = wall_state.min_notional_usdt;
            profile.wall_max_notional_usdt = wall_state.max_notional_usdt;
            profile.wall_refill_ratio = wall_state.refill_ratio;
            profile.wall_recently_disappeared_after_short_life =
                wall_state.recently_disappeared_after_short_life;
            let (risk, reasons) = sweep_risk_for_profile(profile);
            profile.sweep_risk = risk;
            profile.sweep_risk_reasons = reasons;
        }
    }

    fn persistence_for_profile(
        &mut self,
        config: &Config,
        symbol: &str,
        profile: &StructureLiquidityProfile,
        now: DateTime<Utc>,
        mutate_store: bool,
    ) -> WallProfileState {
        let Some((band_bps, wall_side, wall_price, wall_notional)) = profile_primary_wall(profile)
        else {
            return WallProfileState {
                persistence_secs: 0,
                persistence_state: WallPersistenceState::Absent,
                disappear_count: 0,
                reappear_count: 0,
                current_notional_usdt: 0.0,
                min_notional_usdt: 0.0,
                max_notional_usdt: 0.0,
                refill_ratio: 0.0,
                recently_disappeared_after_short_life: false,
            };
        };
        let key = build_key(
            symbol,
            profile.level_price,
            profile.level_side,
            band_bps,
            wall_side,
            wall_price,
        );

        let entry = self.entries.entry(key.clone()).or_insert(WallStateEntry {
            key,
            active: false,
            current_started_at: None,
            last_seen_at: None,
            last_continuous_secs: 0,
            current_notional_usdt: 0.0,
            min_notional_usdt: 0.0,
            max_notional_usdt: 0.0,
            disappear_count: 0,
            reappear_count: 0,
            last_absent_was_short_lived: false,
        });

        if mutate_store {
            let reset_gap = config.liquidity.wall_persistence_reset_gap_secs;
            if !entry.active {
                let should_reset = entry
                    .last_seen_at
                    .map(|last_seen| (now - last_seen).num_seconds() > reset_gap)
                    .unwrap_or(true);
                if should_reset {
                    entry.last_continuous_secs = 0;
                }
                entry.reappear_count = entry.reappear_count.saturating_add(1);
                entry.current_started_at = Some(now);
                entry.active = true;
            }
            entry.last_seen_at = Some(now);
        }
        entry.current_notional_usdt = wall_notional;
        if entry.min_notional_usdt <= 0.0 || wall_notional < entry.min_notional_usdt {
            entry.min_notional_usdt = wall_notional;
        }
        if wall_notional > entry.max_notional_usdt {
            entry.max_notional_usdt = wall_notional;
        }

        if entry.active {
            let secs = entry
                .current_started_at
                .map(|started_at| (now - started_at).num_seconds().max(0) as u64)
                .unwrap_or(entry.last_continuous_secs);
            WallProfileState {
                persistence_secs: secs,
                persistence_state: WallPersistenceState::Active,
                disappear_count: entry.disappear_count,
                reappear_count: entry.reappear_count,
                current_notional_usdt: entry.current_notional_usdt,
                min_notional_usdt: entry.min_notional_usdt,
                max_notional_usdt: entry.max_notional_usdt,
                refill_ratio: refill_ratio(entry.min_notional_usdt, entry.max_notional_usdt),
                recently_disappeared_after_short_life: entry.last_absent_was_short_lived,
            }
        } else {
            WallProfileState {
                persistence_secs: entry.last_continuous_secs,
                persistence_state: WallPersistenceState::Absent,
                disappear_count: entry.disappear_count,
                reappear_count: entry.reappear_count,
                current_notional_usdt: entry.current_notional_usdt,
                min_notional_usdt: entry.min_notional_usdt,
                max_notional_usdt: entry.max_notional_usdt,
                refill_ratio: refill_ratio(entry.min_notional_usdt, entry.max_notional_usdt),
                recently_disappeared_after_short_life: entry.last_absent_was_short_lived,
            }
        }
    }
}

fn profile_primary_wall(
    profile: &StructureLiquidityProfile,
) -> Option<(f64, LiquiditySide, f64, f64)> {
    let preferred_side = profile.level_side;
    for band_bps in [5.0, 3.0, 10.0] {
        if let Some(band) = profile
            .bands
            .iter()
            .find(|band| (band.band_bps - band_bps).abs() < 0.001)
        {
            if let Some(wall) = profile_wall(preferred_side, band) {
                return Some((band.band_bps, wall.side, wall.price, wall.notional_usdt));
            }
        }
    }
    None
}

fn refill_ratio(min_notional: f64, max_notional: f64) -> f64 {
    if max_notional <= 0.0 {
        0.0
    } else {
        (1.0 - min_notional / max_notional).clamp(0.0, 1.0)
    }
}

fn profile_wall<'a>(
    preferred_side: LiquiditySide,
    band: &'a NeighborhoodBandProfile,
) -> Option<&'a LiquidityWallSnapshot> {
    match preferred_side {
        LiquiditySide::Above => band.largest_ask_wall.as_ref(),
        LiquiditySide::Below => band.largest_bid_wall.as_ref(),
    }
}

fn sweep_risk_for_profile(profile: &StructureLiquidityProfile) -> (SweepRisk, Vec<String>) {
    let strength_score = profile.level_sources.len() as u32
        + u32::from(
            profile.level_sources.contains(&LiquiditySource::EqualHigh)
                || profile.level_sources.contains(&LiquiditySource::EqualLow),
        )
        + u32::from(
            profile.level_sources.contains(&LiquiditySource::RangeHigh)
                || profile.level_sources.contains(&LiquiditySource::RangeLow),
        );

    let near_3 = profile
        .bands
        .iter()
        .find(|band| (band.band_bps - 3.0).abs() < 0.001);
    let near_5 = profile
        .bands
        .iter()
        .find(|band| (band.band_bps - 5.0).abs() < 0.001);
    let support_side = profile.level_side;

    let near_3_same_notional = band_same_side_notional(near_3, support_side);
    let near_5_same_notional = band_same_side_notional(near_5, support_side);
    let near_3_same_wall = band_same_side_wall(near_3, support_side);
    let near_5_same_wall = band_same_side_wall(near_5, support_side);
    let thin_near_field = near_3_same_notional < 1_500_000.0 && near_5_same_notional < 3_000_000.0;
    let weak_wall = near_3_same_wall.is_none() && near_5_same_wall.is_none();
    let short_lived = profile.wall_persistence_secs < 30;
    let is_close = profile.level_distance_bps <= 10.0;

    let mut reasons = Vec::new();
    if strength_score >= 4 {
        reasons.push("structure is obvious".to_string());
    }
    if thin_near_field {
        reasons.push("near-field liquidity is thin".to_string());
    }
    if weak_wall || short_lived {
        reasons.push("visible wall is short-lived".to_string());
    }
    if is_close {
        reasons.push("price is already close to the level".to_string());
    }
    reasons.truncate(3);

    let risk = if strength_score >= 4 && thin_near_field && (weak_wall || short_lived) {
        SweepRisk::High
    } else if strength_score >= 3 && !thin_near_field && profile.wall_persistence_secs >= 90 {
        SweepRisk::Low
    } else {
        SweepRisk::Medium
    };

    (risk, reasons)
}

fn band_same_side_notional(band: Option<&NeighborhoodBandProfile>, side: LiquiditySide) -> f64 {
    let Some(band) = band else {
        return 0.0;
    };
    match side {
        LiquiditySide::Above => band.visible_ask_notional_usdt,
        LiquiditySide::Below => band.visible_bid_notional_usdt,
    }
}

fn band_same_side_wall<'a>(
    band: Option<&'a NeighborhoodBandProfile>,
    side: LiquiditySide,
) -> Option<&'a LiquidityWallSnapshot> {
    let Some(band) = band else {
        return None;
    };
    match side {
        LiquiditySide::Above => band.largest_ask_wall.as_ref(),
        LiquiditySide::Below => band.largest_bid_wall.as_ref(),
    }
}

fn build_key(
    symbol: &str,
    structure_level_price: f64,
    structure_side: LiquiditySide,
    band_bps: f64,
    wall_side: LiquiditySide,
    wall_bucket_price: f64,
) -> WallStateKey {
    WallStateKey {
        symbol: symbol.to_string(),
        structure_level_price_key: price_key(structure_level_price),
        structure_side,
        band_bps_key: bps_key(band_bps),
        wall_side,
        wall_bucket_price_key: price_key(wall_bucket_price),
    }
}

fn price_key(price: f64) -> i64 {
    (price * 100.0).round() as i64
}

fn bps_key(bps: f64) -> i64 {
    (bps * 100.0).round() as i64
}

#[cfg(test)]
mod tests {
    use super::WallStateStore;
    use crate::{
        config::Config,
        liquidity::domain::types::{
            LiquiditySide, LiquiditySource, LiquidityWallSnapshot, NeighborhoodBandProfile,
            StructureLiquidityProfile, SweepRisk, WallPersistenceState,
        },
    };
    use chrono::{Duration, Utc};

    fn profile() -> StructureLiquidityProfile {
        StructureLiquidityProfile {
            level_price: 100_000.0,
            level_side: LiquiditySide::Above,
            level_sources: vec![
                LiquiditySource::RangeHigh,
                LiquiditySource::SwingHigh,
                LiquiditySource::EqualHigh,
            ],
            level_strength: 80,
            level_distance_bps: 4.0,
            bands: vec![
                NeighborhoodBandProfile {
                    band_bps: 3.0,
                    visible_bid_qty: 2.0,
                    visible_ask_qty: 10.0,
                    visible_bid_notional_usdt: 200_000.0,
                    visible_ask_notional_usdt: 900_000.0,
                    largest_bid_wall: None,
                    largest_ask_wall: Some(LiquidityWallSnapshot {
                        price: 100_020.0,
                        qty: 10.0,
                        notional_usdt: 900_000.0,
                        distance_bps: 2.0,
                        side: LiquiditySide::Above,
                    }),
                },
                NeighborhoodBandProfile {
                    band_bps: 5.0,
                    visible_bid_qty: 3.0,
                    visible_ask_qty: 12.0,
                    visible_bid_notional_usdt: 300_000.0,
                    visible_ask_notional_usdt: 1_200_000.0,
                    largest_bid_wall: None,
                    largest_ask_wall: Some(LiquidityWallSnapshot {
                        price: 100_030.0,
                        qty: 12.0,
                        notional_usdt: 1_200_000.0,
                        distance_bps: 3.0,
                        side: LiquiditySide::Above,
                    }),
                },
                NeighborhoodBandProfile {
                    band_bps: 10.0,
                    visible_bid_qty: 5.0,
                    visible_ask_qty: 16.0,
                    visible_bid_notional_usdt: 500_000.0,
                    visible_ask_notional_usdt: 1_600_000.0,
                    largest_bid_wall: None,
                    largest_ask_wall: Some(LiquidityWallSnapshot {
                        price: 100_060.0,
                        qty: 16.0,
                        notional_usdt: 1_600_000.0,
                        distance_bps: 6.0,
                        side: LiquiditySide::Above,
                    }),
                },
            ],
            wall_persistence_secs: 0,
            wall_persistence_state: WallPersistenceState::Absent,
            sweep_risk: SweepRisk::Medium,
            sweep_risk_reasons: Vec::new(),
            wall_disappear_count: 0,
            wall_reappear_count: 0,
            wall_current_notional_usdt: 0.0,
            wall_min_notional_usdt: 0.0,
            wall_max_notional_usdt: 0.0,
            wall_refill_ratio: 0.0,
            wall_recently_disappeared_after_short_life: false,
        }
    }

    #[test]
    fn watch_store_accumulates_and_reloads() {
        let config = Config::default();
        let mut store = WallStateStore::default();
        let now = Utc::now();
        let mut profiles = vec![profile()];
        store.apply_watch(&config, "BTCUSDT", &mut profiles, now);
        assert_eq!(
            profiles[0].wall_persistence_state,
            WallPersistenceState::Active
        );

        let later = now + Duration::seconds(42);
        store.apply_watch(&config, "BTCUSDT", &mut profiles, later);
        assert!(profiles[0].wall_persistence_secs >= 42);
    }
}
