use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::liquidity_domain::{CvdTrend, DepthPressure};

const MAINTENANCE_MARGIN_RATE: f64 = 0.004;
const DEFAULT_BAND_SIZE_USDT: f64 = 50.0;
const LEVERAGE_BUCKETS: [(u32, f64); 5] =
    [(5, 0.05), (10, 0.15), (20, 0.30), (50, 0.30), (100, 0.20)];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntryPriceAnchor {
    pub price: f64,
    pub weight: f64,
    pub source: String,
}

impl EntryPriceAnchor {
    pub fn new(price: f64, weight: f64, source: impl Into<String>) -> Self {
        Self {
            price,
            weight,
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidationMapInput {
    pub generated_at_ms: i64,
    pub current_price: f64,
    pub open_interest_base: f64,
    pub oi_age_ms: Option<i64>,
    pub funding_rate: Option<f64>,
    pub basis_rate: f64,
    pub oi_change: f64,
    pub window_return: f64,
    pub cvd_trend: Option<CvdTrend>,
    pub depth_pressure: Option<DepthPressure>,
    pub anchors: Vec<EntryPriceAnchor>,
    pub band_size_bps: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum EstimatedLiquidationConfidence {
    High,
    Medium,
    Low,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EstimatedLiquidationBand {
    pub price_low: f64,
    pub price_high: f64,
    pub long_liquidation_usdt: f64,
    pub short_liquidation_usdt: f64,
    pub total_liquidation_usdt: f64,
    pub strength: u32,
    pub leverage_buckets: Vec<u32>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EstimatedLiquidationMap {
    pub generated_at_ms: i64,
    pub model: String,
    pub ready: bool,
    pub confidence: EstimatedLiquidationConfidence,
    pub current_price: f64,
    pub open_interest_notional_usdt: f64,
    pub band_size_bps: f64,
    pub band_size_usdt: f64,
    pub long_crowding_multiplier: f64,
    pub short_crowding_multiplier: f64,
    pub total_long_liquidation_usdt: f64,
    pub total_short_liquidation_usdt: f64,
    pub bands: Vec<EstimatedLiquidationBand>,
    #[serde(default)]
    pub raw_bands: Vec<EstimatedLiquidationBand>,
    #[serde(default)]
    pub stabilized: bool,
    #[serde(default)]
    pub selected_long_price_low: Option<f64>,
    #[serde(default)]
    pub selected_short_price_low: Option<f64>,
    pub reasons: Vec<String>,
}

#[derive(Default)]
struct BandAccumulator {
    long_usdt: f64,
    short_usdt: f64,
    leverages: Vec<u32>,
    sources: Vec<String>,
}

pub fn estimate_liquidation_map(input: &LiquidationMapInput) -> EstimatedLiquidationMap {
    let band_size_usdt = DEFAULT_BAND_SIZE_USDT;
    let band_size_bps = if input.current_price > 0.0 {
        band_size_usdt / input.current_price * 10_000.0
    } else {
        input.band_size_bps.clamp(1.0, 100.0)
    };
    if input.current_price <= 0.0 || input.open_interest_base <= 0.0 {
        return EstimatedLiquidationMap {
            generated_at_ms: input.generated_at_ms,
            model: "estimated_liquidation_map_v1".to_string(),
            ready: false,
            confidence: EstimatedLiquidationConfidence::Unavailable,
            current_price: input.current_price,
            open_interest_notional_usdt: 0.0,
            band_size_bps,
            band_size_usdt,
            long_crowding_multiplier: 1.0,
            short_crowding_multiplier: 1.0,
            total_long_liquidation_usdt: 0.0,
            total_short_liquidation_usdt: 0.0,
            bands: Vec::new(),
            raw_bands: Vec::new(),
            stabilized: false,
            selected_long_price_low: None,
            selected_short_price_low: None,
            reasons: vec!["open interest or current price unavailable".to_string()],
        };
    }

    let (long_multiplier, short_multiplier, mut reasons) = crowding_multipliers(input);
    let anchors = normalized_anchors(input);
    let oi_notional = input.open_interest_base * input.current_price;
    let mut accumulators = BTreeMap::<i64, BandAccumulator>::new();

    for anchor in &anchors {
        for (leverage, leverage_weight) in LEVERAGE_BUCKETS {
            let leverage = leverage as f64;
            let long_price = anchor.price * (1.0 - 1.0 / leverage + MAINTENANCE_MARGIN_RATE);
            let short_price = anchor.price * (1.0 + 1.0 / leverage - MAINTENANCE_MARGIN_RATE);
            let base_exposure = oi_notional * 0.5 * anchor.weight * leverage_weight;
            add_projection(
                &mut accumulators,
                band_size_usdt,
                long_price,
                base_exposure * long_multiplier,
                0.0,
                leverage as u32,
                &anchor.source,
            );
            add_projection(
                &mut accumulators,
                band_size_usdt,
                short_price,
                0.0,
                base_exposure * short_multiplier,
                leverage as u32,
                &anchor.source,
            );
        }
    }

    let max_exposure = accumulators
        .values()
        .map(|band| band.long_usdt + band.short_usdt)
        .fold(0.0_f64, f64::max);
    let band_width = band_size_usdt;
    let bands = accumulators
        .into_iter()
        .map(|(index, mut accumulator)| {
            accumulator.leverages.sort_unstable();
            accumulator.leverages.dedup();
            accumulator.sources.sort();
            accumulator.sources.dedup();
            let price_low = index as f64 * band_size_usdt;
            let total = accumulator.long_usdt + accumulator.short_usdt;
            EstimatedLiquidationBand {
                price_low,
                price_high: price_low + band_width,
                long_liquidation_usdt: accumulator.long_usdt,
                short_liquidation_usdt: accumulator.short_usdt,
                total_liquidation_usdt: total,
                strength: if max_exposure <= f64::EPSILON {
                    0
                } else {
                    (total / max_exposure * 100.0).round().clamp(0.0, 100.0) as u32
                },
                leverage_buckets: accumulator.leverages,
                sources: accumulator.sources,
            }
        })
        .collect::<Vec<_>>();
    let total_long = bands.iter().map(|band| band.long_liquidation_usdt).sum();
    let total_short = bands.iter().map(|band| band.short_liquidation_usdt).sum();
    let confidence = estimate_confidence(input, anchors.len());
    reasons.push(format!("{} normalized entry anchors", anchors.len()));
    reasons.push("amounts are modeled exposure, not exchange-reported positions".to_string());

    EstimatedLiquidationMap {
        generated_at_ms: input.generated_at_ms,
        model: "estimated_liquidation_map_v1".to_string(),
        ready: !bands.is_empty(),
        confidence,
        current_price: input.current_price,
        open_interest_notional_usdt: oi_notional,
        band_size_bps,
        band_size_usdt,
        long_crowding_multiplier: long_multiplier,
        short_crowding_multiplier: short_multiplier,
        total_long_liquidation_usdt: total_long,
        total_short_liquidation_usdt: total_short,
        bands,
        raw_bands: Vec::new(),
        stabilized: false,
        selected_long_price_low: None,
        selected_short_price_low: None,
        reasons,
    }
}

pub fn stabilize_liquidation_map(
    previous: Option<&EstimatedLiquidationMap>,
    raw: &EstimatedLiquidationMap,
    elapsed_ms: i64,
    tau_ms: i64,
) -> EstimatedLiquidationMap {
    let mut stable = raw.clone();
    stable.model = "estimated_liquidation_map_stable_v1".to_string();
    stable.raw_bands = raw.bands.clone();
    stable.stabilized = true;
    let Some(previous) = previous.filter(|previous| previous.ready) else {
        stable
            .reasons
            .push("first stable snapshot uses raw bands".to_string());
        return stable;
    };
    let elapsed_ms = elapsed_ms.max(1) as f64;
    let tau_ms = tau_ms.max(1) as f64;
    let alpha = (1.0 - (-elapsed_ms / tau_ms).exp()).clamp(0.0, 1.0);
    let mut previous_by_key = previous
        .bands
        .iter()
        .map(|band| (band_key(band.price_low, raw.band_size_usdt), band))
        .collect::<BTreeMap<_, _>>();
    let raw_by_key = raw
        .bands
        .iter()
        .map(|band| (band_key(band.price_low, raw.band_size_usdt), band))
        .collect::<BTreeMap<_, _>>();
    let mut bands = Vec::with_capacity(previous_by_key.len().max(raw_by_key.len()));

    for (key, raw_band) in &raw_by_key {
        let previous_band = previous_by_key.remove(key);
        bands.push(smoothed_band(previous_band, Some(raw_band), alpha));
    }
    for previous_band in previous_by_key.into_values() {
        bands.push(smoothed_band(Some(previous_band), None, alpha));
    }
    bands.sort_by(|left, right| left.price_low.total_cmp(&right.price_low));
    let max_exposure_before_prune = bands
        .iter()
        .map(|band| band.total_liquidation_usdt)
        .fold(0.0_f64, f64::max);
    if max_exposure_before_prune > f64::EPSILON {
        bands.retain(|band| band.total_liquidation_usdt >= max_exposure_before_prune * 0.001);
    }
    let max_exposure = bands
        .iter()
        .map(|band| band.total_liquidation_usdt)
        .fold(0.0_f64, f64::max);
    for band in &mut bands {
        band.strength = if max_exposure <= f64::EPSILON {
            0
        } else {
            (band.total_liquidation_usdt / max_exposure * 100.0)
                .round()
                .clamp(0.0, 100.0) as u32
        };
    }
    stable.total_long_liquidation_usdt = bands.iter().map(|band| band.long_liquidation_usdt).sum();
    stable.total_short_liquidation_usdt =
        bands.iter().map(|band| band.short_liquidation_usdt).sum();
    stable.bands = bands;
    stable
        .reasons
        .push(format!("time EMA alpha={alpha:.4} tau_ms={tau_ms:.0}"));
    stable
}

fn band_key(price_low: f64, band_size_usdt: f64) -> i64 {
    (price_low / band_size_usdt.max(f64::EPSILON)).round() as i64
}

fn smoothed_band(
    previous: Option<&EstimatedLiquidationBand>,
    raw: Option<&EstimatedLiquidationBand>,
    alpha: f64,
) -> EstimatedLiquidationBand {
    let template = raw.or(previous).expect("at least one band is present");
    let previous_long = previous.map_or(0.0, |band| band.long_liquidation_usdt);
    let previous_short = previous.map_or(0.0, |band| band.short_liquidation_usdt);
    let raw_long = raw.map_or(0.0, |band| band.long_liquidation_usdt);
    let raw_short = raw.map_or(0.0, |band| band.short_liquidation_usdt);
    let long = previous_long + alpha * (raw_long - previous_long);
    let short = previous_short + alpha * (raw_short - previous_short);
    let mut band = template.clone();
    band.long_liquidation_usdt = long;
    band.short_liquidation_usdt = short;
    band.total_liquidation_usdt = long + short;
    band
}

fn normalized_anchors(input: &LiquidationMapInput) -> Vec<EntryPriceAnchor> {
    let mut anchors = input
        .anchors
        .iter()
        .filter(|anchor| anchor.price > 0.0 && anchor.weight > 0.0)
        .cloned()
        .collect::<Vec<_>>();
    if anchors.is_empty() {
        anchors.push(EntryPriceAnchor::new(
            input.current_price,
            1.0,
            "current_price_fallback",
        ));
    }
    let total_weight = anchors.iter().map(|anchor| anchor.weight).sum::<f64>();
    for anchor in &mut anchors {
        anchor.weight /= total_weight;
    }
    anchors
}

fn crowding_multipliers(input: &LiquidationMapInput) -> (f64, f64, Vec<String>) {
    let mut tilt = 0.0_f64;
    let mut reasons = Vec::new();
    if let Some(funding) = input.funding_rate.filter(|value| value.is_finite()) {
        let contribution = (funding / 0.001).clamp(-1.0, 1.0) * 0.08;
        tilt += contribution;
        reasons.push(format!("funding tilt {contribution:+.3}"));
    }
    let basis_contribution = (input.basis_rate / 0.004).clamp(-1.0, 1.0) * 0.06;
    tilt += basis_contribution;
    if basis_contribution.abs() > 0.001 {
        reasons.push(format!("basis tilt {basis_contribution:+.3}"));
    }
    if input.oi_change > 0.0 && input.window_return.abs() > 0.0005 {
        let contribution = input.window_return.signum() * 0.05;
        tilt += contribution;
        reasons.push(format!("price/OI buildup tilt {contribution:+.3}"));
    }
    match input.cvd_trend {
        Some(CvdTrend::Up) => tilt += 0.04,
        Some(CvdTrend::Down) => tilt -= 0.04,
        _ => {}
    }
    match input.depth_pressure {
        Some(DepthPressure::BuyStrengthening) => tilt += 0.03,
        Some(DepthPressure::SellStrengthening) => tilt -= 0.03,
        _ => {}
    }
    tilt = tilt.clamp(-0.25, 0.25);
    (
        (1.0 + tilt).clamp(0.75, 1.25),
        (1.0 - tilt).clamp(0.75, 1.25),
        reasons,
    )
}

#[allow(clippy::too_many_arguments)]
fn add_projection(
    bands: &mut BTreeMap<i64, BandAccumulator>,
    band_size_usdt: f64,
    liquidation_price: f64,
    long_usdt: f64,
    short_usdt: f64,
    leverage: u32,
    source: &str,
) {
    if liquidation_price <= 0.0 {
        return;
    }
    let index = (liquidation_price / band_size_usdt).floor() as i64;
    let band = bands.entry(index).or_default();
    band.long_usdt += long_usdt;
    band.short_usdt += short_usdt;
    band.leverages.push(leverage);
    band.sources.push(source.to_string());
}

fn estimate_confidence(
    input: &LiquidationMapInput,
    anchor_count: usize,
) -> EstimatedLiquidationConfidence {
    let mut score = 0;
    if input.oi_age_ms.is_some_and(|age| age <= 120_000) {
        score += 2;
    }
    if input.funding_rate.is_some() {
        score += 1;
    }
    if anchor_count >= 2 {
        score += 2;
    }
    if input.cvd_trend.is_some() {
        score += 1;
    }
    if input.depth_pressure.is_some() {
        score += 1;
    }
    match score {
        6.. => EstimatedLiquidationConfidence::High,
        4..=5 => EstimatedLiquidationConfidence::Medium,
        _ => EstimatedLiquidationConfidence::Low,
    }
}
