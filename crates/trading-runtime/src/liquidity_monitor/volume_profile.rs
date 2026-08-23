use super::*;
#[derive(Debug, Clone, Copy, Default)]
struct VolumeBucket {
    volume: f64,
    buy_volume: f64,
    sell_volume: f64,
}

#[derive(Debug, Clone, Default)]
struct MinuteVolumeBucket {
    oldest_trade_at: Option<DateTime<Utc>>,
    trade_count: usize,
    price_levels: BTreeMap<i64, VolumeBucket>,
}

#[derive(Debug, Clone)]
pub struct MinuteVolumeBuckets {
    max_minutes: usize,
    minutes: BTreeMap<i64, MinuteVolumeBucket>,
}

impl MinuteVolumeBuckets {
    pub fn new(max_minutes: usize) -> Self {
        Self {
            max_minutes: max_minutes.max(1),
            minutes: BTreeMap::new(),
        }
    }

    pub fn push(&mut self, trade: AggTradeSample) {
        if trade.price <= 0.0
            || !trade.price.is_finite()
            || trade.quantity <= 0.0
            || !trade.quantity.is_finite()
        {
            return;
        }
        const PRICE_SCALE: f64 = 1_000_000.0;
        let minute_key = trade.ts.timestamp().div_euclid(60);
        let price_key = (trade.price * PRICE_SCALE).round() as i64;
        let minute = self.minutes.entry(minute_key).or_default();
        minute.oldest_trade_at = Some(
            minute
                .oldest_trade_at
                .map_or(trade.ts, |oldest| oldest.min(trade.ts)),
        );
        minute.trade_count = minute.trade_count.saturating_add(1);
        let level = minute.price_levels.entry(price_key).or_default();
        level.volume += trade.quantity;
        if trade.aggressive_buy {
            level.buy_volume += trade.quantity;
        } else {
            level.sell_volume += trade.quantity;
        }
        while self.minutes.len() > self.max_minutes {
            let Some(oldest) = self.minutes.keys().next().copied() else {
                break;
            };
            self.minutes.remove(&oldest);
        }
    }

    pub fn len(&self) -> usize {
        self.minutes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.minutes.is_empty()
    }
}

pub fn build_tick_volume_profiles(
    trades: &RollingBuffer<AggTradeSample>,
    now: DateTime<Utc>,
    current_price: f64,
) -> Vec<TickVolumeProfileSnapshot> {
    [600, 3_600, 14_400, 86_400]
        .into_iter()
        .filter_map(|window_secs| {
            build_tick_volume_profile(trades, now, current_price, window_secs, 5.0, 0.70, 5)
        })
        .collect()
}

pub fn build_tick_volume_profiles_from_buckets(
    buckets: &MinuteVolumeBuckets,
    now: DateTime<Utc>,
    current_price: f64,
) -> Vec<TickVolumeProfileSnapshot> {
    [600, 3_600, 14_400, 86_400]
        .into_iter()
        .filter_map(|window_secs| {
            build_tick_volume_profile_from_buckets(
                buckets,
                now,
                current_price,
                window_secs,
                5.0,
                0.70,
                5,
            )
        })
        .collect()
}

fn build_tick_volume_profile_from_buckets(
    minute_buckets: &MinuteVolumeBuckets,
    now: DateTime<Utc>,
    current_price: f64,
    window_secs: u64,
    bucket_bps: f64,
    value_area_pct: f64,
    top_nodes: usize,
) -> Option<TickVolumeProfileSnapshot> {
    if minute_buckets.is_empty()
        || current_price <= 0.0
        || bucket_bps <= 0.0
        || window_secs == 0
        || top_nodes == 0
    {
        return None;
    }
    let bucket_size = current_price * bucket_bps / 10_000.0;
    if bucket_size <= f64::EPSILON || !bucket_size.is_finite() {
        return None;
    }

    const PRICE_SCALE: f64 = 1_000_000.0;
    let cutoff = now - Duration::seconds(window_secs as i64);
    let cutoff_minute = cutoff.timestamp().div_euclid(60);
    let mut buckets: BTreeMap<i64, VolumeBucket> = BTreeMap::new();
    let mut trade_count = 0usize;
    let mut oldest_included_trade = None;
    for (_, minute) in minute_buckets.minutes.range(cutoff_minute..) {
        trade_count = trade_count.saturating_add(minute.trade_count);
        if let Some(oldest) = minute.oldest_trade_at {
            oldest_included_trade = Some(
                oldest_included_trade.map_or(oldest, |current: DateTime<Utc>| current.min(oldest)),
            );
        }
        for (price_key, volume) in &minute.price_levels {
            let price = *price_key as f64 / PRICE_SCALE;
            let target_key = (price / bucket_size).floor() as i64;
            let target = buckets.entry(target_key).or_default();
            target.volume += volume.volume;
            target.buy_volume += volume.buy_volume;
            target.sell_volume += volume.sell_volume;
        }
    }
    build_tick_volume_profile_snapshot(
        buckets,
        trade_count,
        oldest_included_trade,
        now,
        current_price,
        window_secs,
        bucket_size,
        value_area_pct,
        top_nodes,
    )
}

pub fn build_tick_volume_profile(
    trades: &RollingBuffer<AggTradeSample>,
    now: DateTime<Utc>,
    current_price: f64,
    window_secs: u64,
    bucket_bps: f64,
    value_area_pct: f64,
    top_nodes: usize,
) -> Option<TickVolumeProfileSnapshot> {
    if trades.is_empty()
        || current_price <= 0.0
        || bucket_bps <= 0.0
        || window_secs == 0
        || top_nodes == 0
    {
        return None;
    }
    let bucket_size = current_price * bucket_bps / 10_000.0;
    if bucket_size <= f64::EPSILON || !bucket_size.is_finite() {
        return None;
    }

    let cutoff = now - Duration::seconds(window_secs as i64);
    let mut buckets: BTreeMap<i64, VolumeBucket> = BTreeMap::new();
    let mut trade_count = 0usize;
    let mut oldest_included_trade = None;
    for trade in trades.iter().rev() {
        if trade.ts < cutoff {
            break;
        }
        if trade.price <= 0.0 || trade.quantity <= 0.0 {
            continue;
        }
        trade_count += 1;
        oldest_included_trade = Some(trade.ts);
        let bucket_key = (trade.price / bucket_size).floor() as i64;
        let bucket = buckets.entry(bucket_key).or_default();
        bucket.volume += trade.quantity;
        if trade.aggressive_buy {
            bucket.buy_volume += trade.quantity;
        } else {
            bucket.sell_volume += trade.quantity;
        }
    }
    build_tick_volume_profile_snapshot(
        buckets,
        trade_count,
        oldest_included_trade,
        now,
        current_price,
        window_secs,
        bucket_size,
        value_area_pct,
        top_nodes,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_tick_volume_profile_snapshot(
    buckets: BTreeMap<i64, VolumeBucket>,
    trade_count: usize,
    oldest_included_trade: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    current_price: f64,
    window_secs: u64,
    bucket_size: f64,
    value_area_pct: f64,
    top_nodes: usize,
) -> Option<TickVolumeProfileSnapshot> {
    if buckets.is_empty() {
        return None;
    }
    let mut nodes: Vec<VolumeProfileNode> = buckets
        .iter()
        .map(|(bucket, volume)| volume_profile_node(*bucket, *volume, bucket_size, current_price))
        .collect();
    nodes.sort_by(|a, b| b.volume.total_cmp(&a.volume));
    let poc_price = nodes.first().map(|node| node.price);
    let total_volume = nodes.iter().map(|node| node.volume).sum::<f64>();
    let buy_volume = nodes.iter().map(|node| node.buy_volume).sum::<f64>();
    let sell_volume = nodes.iter().map(|node| node.sell_volume).sum::<f64>();
    let delta_volume = buy_volume - sell_volume;
    let (value_area_low, value_area_high) =
        value_area_bounds(&nodes, total_volume, value_area_pct.clamp(0.0, 1.0));

    let mut by_price = nodes.clone();
    by_price.sort_by(|a, b| a.price.total_cmp(&b.price));
    let nearest_upper_hvn = nearest_node(&nodes, current_price, true);
    let nearest_lower_hvn = nearest_node(&nodes, current_price, false);
    let nearest_upper_lvn = nearest_low_volume_node(&by_price, current_price, true, top_nodes);
    let nearest_lower_lvn = nearest_low_volume_node(&by_price, current_price, false, top_nodes);

    let buy_poc_price = nodes
        .iter()
        .max_by(|a, b| a.buy_volume.total_cmp(&b.buy_volume))
        .map(|node| node.price);
    let sell_poc_price = nodes
        .iter()
        .max_by(|a, b| a.sell_volume.total_cmp(&b.sell_volume))
        .map(|node| node.price);
    let delta_poc_price = nodes
        .iter()
        .max_by(|a, b| a.delta_volume.abs().total_cmp(&b.delta_volume.abs()))
        .map(|node| node.price);

    let coverage_secs = oldest_included_trade
        .map(|oldest| (now - oldest).num_seconds().max(0) as u64)
        .unwrap_or(0);
    Some(TickVolumeProfileSnapshot {
        // A long profile is not an independent confirmation until its own
        // requested horizon is covered. Allow one candle interval for the
        // timestamp boundary, but never substitute a shorter window.
        ready: trade_count > 0 && coverage_secs.saturating_add(60) >= window_secs,
        window_secs,
        coverage_secs,
        bucket_size,
        trade_count,
        total_volume,
        buy_volume,
        sell_volume,
        delta_volume,
        poc_price,
        value_area_high,
        value_area_low,
        nearest_upper_hvn,
        nearest_lower_hvn,
        nearest_upper_lvn,
        nearest_lower_lvn,
        buy_poc_price,
        sell_poc_price,
        delta_poc_price,
        current_position: classify_volume_profile_position(
            current_price,
            value_area_low,
            value_area_high,
        ),
    })
}

fn volume_profile_node(
    bucket: i64,
    volume: VolumeBucket,
    bucket_size: f64,
    current_price: f64,
) -> VolumeProfileNode {
    let price = bucket as f64 * bucket_size;
    VolumeProfileNode {
        price,
        volume: volume.volume,
        buy_volume: volume.buy_volume,
        sell_volume: volume.sell_volume,
        delta_volume: volume.buy_volume - volume.sell_volume,
        distance_bps: distance_bps(price, current_price),
    }
}

fn value_area_bounds(
    nodes_by_volume_desc: &[VolumeProfileNode],
    total_volume: f64,
    value_area_pct: f64,
) -> (Option<f64>, Option<f64>) {
    if nodes_by_volume_desc.is_empty() || total_volume <= 0.0 {
        return (None, None);
    }
    let target = total_volume * value_area_pct;
    let mut covered = 0.0;
    let mut low = f64::MAX;
    let mut high = f64::MIN;
    for node in nodes_by_volume_desc {
        covered += node.volume;
        low = low.min(node.price);
        high = high.max(node.price);
        if covered >= target {
            break;
        }
    }
    (Some(low), Some(high))
}

fn nearest_node(
    nodes_by_volume_desc: &[VolumeProfileNode],
    current_price: f64,
    above_or_equal: bool,
) -> Option<VolumeProfileNode> {
    nodes_by_volume_desc
        .iter()
        .filter(|node| {
            if above_or_equal {
                node.price >= current_price
            } else {
                node.price < current_price
            }
        })
        .min_by(|a, b| a.distance_bps.total_cmp(&b.distance_bps))
        .cloned()
}

fn nearest_low_volume_node(
    nodes_by_price: &[VolumeProfileNode],
    current_price: f64,
    above_or_equal: bool,
    limit: usize,
) -> Option<VolumeProfileNode> {
    let mut candidates: Vec<_> = nodes_by_price
        .iter()
        .filter(|node| {
            if above_or_equal {
                node.price >= current_price
            } else {
                node.price < current_price
            }
        })
        .cloned()
        .collect();
    candidates.sort_by(|a, b| a.distance_bps.total_cmp(&b.distance_bps));
    candidates
        .into_iter()
        .take(limit)
        .min_by(|a, b| a.volume.total_cmp(&b.volume))
}

fn classify_volume_profile_position(
    current_price: f64,
    value_area_low: Option<f64>,
    value_area_high: Option<f64>,
) -> VolumeProfilePosition {
    let (Some(low), Some(high)) = (value_area_low, value_area_high) else {
        return VolumeProfilePosition::Unknown;
    };
    if current_price < low {
        VolumeProfilePosition::BelowValueArea
    } else if current_price > high {
        VolumeProfilePosition::AboveValueArea
    } else {
        VolumeProfilePosition::InsideValueArea
    }
}
