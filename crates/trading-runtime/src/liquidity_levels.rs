use trading_core::{
    liquidity_domain::{
        CurrentPriceSource, LiquidityLevel, LiquidityMap, LiquiditySide, LiquiditySource,
        LiquidityStatus, OrderBookDepthLevel, OrderBookStatus, OrderBookSummary,
        StructureLiquidityProfile, SweepRisk, WallPersistenceState,
    },
    market_data::Candle,
    rolling_buffer::RollingBuffer,
};
use trading_infra::orderbook::OrderBook;

#[derive(Debug, Clone, PartialEq)]
pub struct LiquidityLevelPolicy {
    pub range_window_1m: usize,
    pub swing_left_right: usize,
    pub equal_level_tolerance_bps: f64,
    pub wall_search_bps: f64,
    pub top_n_levels: usize,
    pub profile_top_n: usize,
}

pub fn build_liquidity_map_with_policy(
    policy: &LiquidityLevelPolicy,
    futures_1m: &RollingBuffer<Candle>,
    orderbook: Option<&OrderBook>,
    current_price: f64,
    current_price_source: CurrentPriceSource,
    window_open: f64,
    window_high: f64,
    window_low: f64,
) -> LiquidityMap {
    let candles = futures_1m.values();
    let range_window = policy.range_window_1m.min(candles.len());
    let orderbook_status = orderbook
        .map(OrderBook::status)
        .unwrap_or(OrderBookStatus::Unavailable);

    if range_window == 0 || current_price <= 0.0 {
        return LiquidityMap {
            status: LiquidityStatus::WarmingUp,
            orderbook_status,
            current_price,
            current_price_source,
            range_high: None,
            range_low: None,
            window_open,
            window_high: None,
            window_low: None,
            orderbook_summary: orderbook
                .map(|book| summarize_orderbook(policy, book, current_price)),
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: None,
        };
    }

    let recent = &candles[candles.len() - range_window..];
    let range_high = recent.iter().map(|c| c.high).fold(f64::MIN, f64::max);
    let range_low = recent.iter().map(|c| c.low).fold(f64::MAX, f64::min);
    let mut above = Vec::new();
    let mut below = Vec::new();

    push_level(
        &mut above,
        range_high,
        LiquiditySide::Above,
        LiquiditySource::RangeHigh,
        60,
        None,
        None,
        current_price,
        policy.equal_level_tolerance_bps,
    );
    push_level(
        &mut below,
        range_low,
        LiquiditySide::Below,
        LiquiditySource::RangeLow,
        60,
        None,
        None,
        current_price,
        policy.equal_level_tolerance_bps,
    );
    push_level(
        &mut above,
        window_high,
        LiquiditySide::Above,
        LiquiditySource::WindowHigh,
        45,
        None,
        None,
        current_price,
        policy.equal_level_tolerance_bps,
    );
    push_level(
        &mut below,
        window_low,
        LiquiditySide::Below,
        LiquiditySource::WindowLow,
        45,
        None,
        None,
        current_price,
        policy.equal_level_tolerance_bps,
    );

    let swings = swing_levels(&candles, policy.swing_left_right);
    for price in swings.highs {
        push_level(
            &mut above,
            price,
            LiquiditySide::Above,
            LiquiditySource::SwingHigh,
            50,
            None,
            None,
            current_price,
            policy.equal_level_tolerance_bps,
        );
    }
    for price in swings.lows {
        push_level(
            &mut below,
            price,
            LiquiditySide::Below,
            LiquiditySource::SwingLow,
            50,
            None,
            None,
            current_price,
            policy.equal_level_tolerance_bps,
        );
    }
    mark_equal_levels(&mut above, LiquiditySource::EqualHigh);
    mark_equal_levels(&mut below, LiquiditySource::EqualLow);

    sort_and_truncate(&mut above, policy.top_n_levels);
    sort_and_truncate(&mut below, policy.top_n_levels);
    let structure_profiles = build_structure_profiles(policy, &above, &below);

    LiquidityMap {
        status: if orderbook_status == OrderBookStatus::Ready {
            LiquidityStatus::Ready
        } else {
            LiquidityStatus::CandleOnly
        },
        orderbook_status,
        current_price,
        current_price_source,
        range_high: Some(range_high),
        range_low: Some(range_low),
        window_open,
        window_high: Some(window_high),
        window_low: Some(window_low),
        orderbook_summary: orderbook.map(|book| summarize_orderbook(policy, book, current_price)),
        above,
        below,
        structure_profiles,
        monitor: None,
    }
}

#[derive(Debug, Default)]
struct SwingLevels {
    highs: Vec<f64>,
    lows: Vec<f64>,
}

fn swing_levels(candles: &[Candle], left_right: usize) -> SwingLevels {
    if candles.len() < left_right * 2 + 1 {
        return SwingLevels::default();
    }
    let mut levels = SwingLevels::default();
    for idx in left_right..candles.len() - left_right {
        let center = &candles[idx];
        let left = &candles[idx - left_right..idx];
        let right = &candles[idx + 1..=idx + left_right];
        if left.iter().all(|c| center.high > c.high) && right.iter().all(|c| center.high > c.high) {
            levels.highs.push(center.high);
        }
        if left.iter().all(|c| center.low < c.low) && right.iter().all(|c| center.low < c.low) {
            levels.lows.push(center.low);
        }
    }
    levels
}

fn push_level(
    levels: &mut Vec<LiquidityLevel>,
    price: f64,
    side: LiquiditySide,
    source: LiquiditySource,
    strength: u32,
    quantity: Option<f64>,
    notional_usdt: Option<f64>,
    current_price: f64,
    merge_tolerance_bps: f64,
) {
    if price <= 0.0 || current_price <= 0.0 {
        return;
    }
    if side == LiquiditySide::Above && price < current_price {
        return;
    }
    if side == LiquiditySide::Below && price > current_price {
        return;
    }
    let distance = distance_bps(price, current_price);
    if let Some(existing) = levels
        .iter_mut()
        .find(|level| distance_bps(level.price, price) <= merge_tolerance_bps)
    {
        if !existing.source.contains(&source) {
            existing.source.push(source);
        }
        existing.strength = existing.strength.max(strength).saturating_add(5).min(100);
        existing.quantity = match (existing.quantity, quantity) {
            (Some(a), Some(b)) => Some(a + b),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        existing.notional_usdt = match (existing.notional_usdt, notional_usdt) {
            (Some(a), Some(b)) => Some(a + b),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        existing.distance_bps = existing.distance_bps.min(distance);
        return;
    }
    levels.push(LiquidityLevel {
        price,
        side,
        source: vec![source],
        strength,
        quantity,
        notional_usdt,
        distance_bps: distance,
    });
}

fn mark_equal_levels(levels: &mut [LiquidityLevel], source: LiquiditySource) {
    for level in levels {
        if level.source.len() > 1 && !level.source.contains(&source) {
            level.source.push(source);
            level.strength = level.strength.max(75);
        }
    }
}

fn sort_and_truncate(levels: &mut Vec<LiquidityLevel>, top_n: usize) {
    levels.sort_by(|a, b| {
        b.strength.cmp(&a.strength).then_with(|| {
            a.distance_bps
                .partial_cmp(&b.distance_bps)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    levels.truncate(top_n);
}

fn distance_bps(price: f64, current_price: f64) -> f64 {
    if current_price <= 0.0 {
        0.0
    } else {
        ((price - current_price).abs() / current_price) * 10_000.0
    }
}

fn build_structure_profiles(
    policy: &LiquidityLevelPolicy,
    above: &[LiquidityLevel],
    below: &[LiquidityLevel],
) -> Vec<StructureLiquidityProfile> {
    // V1 bands/wall identities are historical only. Candle levels and raw
    // order-book facts remain available; V2 owns all live wall inference.
    structure_levels(above, below)
        .into_iter()
        .take(policy.profile_top_n)
        .map(empty_profile)
        .collect()
}

fn structure_levels<'a>(
    above: &'a [LiquidityLevel],
    below: &'a [LiquidityLevel],
) -> Vec<&'a LiquidityLevel> {
    let mut levels = above.iter().chain(below.iter()).collect::<Vec<_>>();
    levels.sort_by(|a, b| {
        b.strength.cmp(&a.strength).then_with(|| {
            a.distance_bps
                .partial_cmp(&b.distance_bps)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    levels
}

fn empty_profile(level: &LiquidityLevel) -> StructureLiquidityProfile {
    StructureLiquidityProfile {
        level_price: level.price,
        level_side: level.side,
        level_sources: level.source.clone(),
        level_strength: level.strength,
        level_distance_bps: level.distance_bps,
        bands: Vec::new(),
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

fn summarize_orderbook(
    policy: &LiquidityLevelPolicy,
    book: &OrderBook,
    current_price: f64,
) -> OrderBookSummary {
    let best_bid = book.best_bid().map(|level| level.price);
    let best_ask = book.best_ask().map(|level| level.price);
    let spread = match (best_bid, best_ask) {
        (Some(bid), Some(ask)) if ask >= bid => Some(ask - bid),
        _ => None,
    };
    let spread_bps = spread.map(|value| {
        if current_price <= 0.0 {
            0.0
        } else {
            (value / current_price) * 10_000.0
        }
    });

    let bids = book
        .bids()
        .into_iter()
        .filter(|level| distance_bps(level.price, current_price) <= policy.wall_search_bps)
        .collect::<Vec<_>>();
    let asks = book
        .asks()
        .into_iter()
        .filter(|level| distance_bps(level.price, current_price) <= policy.wall_search_bps)
        .collect::<Vec<_>>();

    OrderBookSummary {
        last_update_id: book.last_update_id(),
        best_bid,
        best_ask,
        spread,
        spread_bps,
        visible_bid_notional_usdt: bids.iter().map(|level| level.price * level.quantity).sum(),
        visible_ask_notional_usdt: asks.iter().map(|level| level.price * level.quantity).sum(),
        visible_bid_quantity: bids.iter().map(|level| level.quantity).sum(),
        visible_ask_quantity: asks.iter().map(|level| level.quantity).sum(),
        visible_bid_levels: bids.len(),
        visible_ask_levels: asks.len(),
        top_bids: bids
            .iter()
            .take(5)
            .map(|level| OrderBookDepthLevel {
                price: level.price,
                quantity: level.quantity,
                notional_usdt: level.price * level.quantity,
                distance_bps: distance_bps(level.price, current_price),
            })
            .collect(),
        top_asks: asks
            .iter()
            .take(5)
            .map(|level| OrderBookDepthLevel {
                price: level.price,
                quantity: level.quantity,
                notional_usdt: level.price * level.quantity,
                distance_bps: distance_bps(level.price, current_price),
            })
            .collect(),
    }
}
