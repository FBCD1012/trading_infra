use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::OptionTypeV1;

pub const BTC_OPTION_TRADE_SCHEMA_V1: &str = "btc_option_trade.v1";
pub const BTC_OPTION_LARGE_TRADE_WINDOW_SCHEMA_V1: &str = "btc_option_large_trade_window.v1";
const TEN_MINUTES_MS: i64 = 600_000;
const MAX_EXCHANGE_CLOCK_SKEW_MS: i64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LargeTradeSourceV1 {
    PublicTrade,
    OfficialBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LargeTradeClassV1 {
    OfficialBlock,
    EmpiricalLarge,
    Ordinary,
    Unresolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LargeTradeReasonV1 {
    OfficialBlockSource,
    BelowAbsoluteFloor,
    InsufficientReferenceHistory,
    MeetsAbsoluteAndQuantileThresholds,
    BelowRollingQuantile,
    MissingMoneynessContext,
    OutOfOrderPublicTrade,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BtcOptionTradeInputV1 {
    pub source: LargeTradeSourceV1,
    pub exchange_id: u64,
    pub trade_id: u64,
    pub symbol: String,
    pub trade_time_ms: i64,
    pub event_time_ms: Option<i64>,
    pub received_time_ms: i64,
    pub price: f64,
    pub signed_quantity: f64,
    pub premium_notional: f64,
    pub side: Option<i8>,
    pub option_type: OptionTypeV1,
    pub expiry_ms: i64,
    pub strike: f64,
    pub underlying_price: Option<f64>,
    pub delta: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionTradeV1 {
    pub schema_version: String,
    pub source: LargeTradeSourceV1,
    pub exchange_id: u64,
    pub trade_id: u64,
    pub symbol: String,
    pub trade_time_ms: i64,
    pub event_time_ms: Option<i64>,
    pub received_time_ms: i64,
    pub price: f64,
    pub signed_quantity: f64,
    pub premium_notional_usdt: f64,
    pub side: Option<i8>,
    pub option_type: OptionTypeV1,
    pub expiry_ms: i64,
    pub strike: f64,
    pub underlying_price: Option<f64>,
    pub delta: Option<f64>,
    pub classification: LargeTradeClassV1,
    pub reason: LargeTradeReasonV1,
    pub reference_sample_count: usize,
    pub reference_quantile_usdt: Option<f64>,
}

impl BtcOptionTradeV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == BTC_OPTION_TRADE_SCHEMA_V1,
            "unsupported option trade schema"
        );
        ensure!(self.symbol.starts_with("BTC-"), "non-BTC option trade");
        ensure!(
            self.trade_time_ms >= 0
                && self
                    .received_time_ms
                    .saturating_add(MAX_EXCHANGE_CLOCK_SKEW_MS)
                    >= self.trade_time_ms,
            "invalid option trade clocks"
        );
        ensure!(
            self.event_time_ms.is_none_or(|event| {
                event >= self.trade_time_ms
                    && event
                        <= self
                            .received_time_ms
                            .saturating_add(MAX_EXCHANGE_CLOCK_SKEW_MS)
            }),
            "invalid option trade event clock"
        );
        ensure!(
            self.price.is_finite() && self.price > 0.0,
            "invalid option trade price"
        );
        ensure!(
            self.signed_quantity.is_finite() && self.signed_quantity != 0.0,
            "invalid option trade quantity"
        );
        ensure!(
            self.premium_notional_usdt.is_finite() && self.premium_notional_usdt >= 0.0,
            "invalid option trade premium notional"
        );
        ensure!(
            self.side.is_none_or(|side| matches!(side, -1 | 1)),
            "invalid option trade side"
        );
        ensure!(self.expiry_ms > self.trade_time_ms, "expired option trade");
        ensure!(
            self.strike.is_finite() && self.strike > 0.0,
            "invalid option strike"
        );
        ensure!(
            self.underlying_price
                .is_none_or(|value| value.is_finite() && value > 0.0),
            "invalid option underlying price"
        );
        ensure!(
            self.delta.is_none_or(f64::is_finite),
            "invalid option delta"
        );
        ensure!(
            self.reference_quantile_usdt
                .is_none_or(|value| value.is_finite() && value >= 0.0),
            "invalid option reference quantile"
        );
        Ok(())
    }

    pub fn is_large(&self) -> bool {
        matches!(
            self.classification,
            LargeTradeClassV1::OfficialBlock | LargeTradeClassV1::EmpiricalLarge
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LargeTradePolicyV1 {
    pub absolute_floor_usdt: f64,
    pub quantile: f64,
    pub minimum_reference_samples: usize,
    pub reference_lookback_ms: i64,
    pub maximum_reference_samples_per_bucket: usize,
    pub moneyness_band_bps: f64,
    pub settlement_lateness_ms: i64,
}

impl Default for LargeTradePolicyV1 {
    fn default() -> Self {
        Self {
            absolute_floor_usdt: 50_000.0,
            quantile: 0.99,
            minimum_reference_samples: 100,
            reference_lookback_ms: 86_400_000,
            maximum_reference_samples_per_bucket: 10_000,
            moneyness_band_bps: 500.0,
            settlement_lateness_ms: 5_000,
        }
    }
}

impl LargeTradePolicyV1 {
    pub fn validate(self) -> anyhow::Result<Self> {
        ensure!(
            self.absolute_floor_usdt.is_finite() && self.absolute_floor_usdt >= 0.0,
            "invalid large-trade floor"
        );
        ensure!(
            self.quantile.is_finite() && self.quantile > 0.0 && self.quantile <= 1.0,
            "invalid large-trade quantile"
        );
        ensure!(
            self.minimum_reference_samples > 0,
            "large-trade reference sample minimum must be positive"
        );
        ensure!(
            self.reference_lookback_ms > 0,
            "large-trade lookback must be positive"
        );
        ensure!(
            self.maximum_reference_samples_per_bucket >= self.minimum_reference_samples,
            "large-trade reference capacity is too small"
        );
        ensure!(
            self.moneyness_band_bps.is_finite() && self.moneyness_band_bps > 0.0,
            "invalid moneyness band"
        );
        ensure!(
            self.settlement_lateness_ms >= 0,
            "invalid large-trade settlement lateness"
        );
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReferenceBucket {
    option_type: OptionTypeKey,
    expiry_ms: i64,
    moneyness_band: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OptionTypeKey {
    Call,
    Put,
}

impl From<OptionTypeV1> for OptionTypeKey {
    fn from(value: OptionTypeV1) -> Self {
        match value {
            OptionTypeV1::Call => Self::Call,
            OptionTypeV1::Put => Self::Put,
        }
    }
}

pub struct LargeTradeClassifierV1 {
    policy: LargeTradePolicyV1,
    seen: BTreeSet<(String, u64)>,
    histories: BTreeMap<ReferenceBucket, VecDeque<(i64, f64)>>,
    latest_public_trade_time_ms: Option<i64>,
}

impl LargeTradeClassifierV1 {
    pub fn new(policy: LargeTradePolicyV1) -> anyhow::Result<Self> {
        Ok(Self {
            policy: policy.validate()?,
            seen: BTreeSet::new(),
            histories: BTreeMap::new(),
            latest_public_trade_time_ms: None,
        })
    }

    pub fn classify(
        &mut self,
        input: BtcOptionTradeInputV1,
    ) -> anyhow::Result<Option<BtcOptionTradeV1>> {
        let dedupe_key = (input.symbol.clone(), input.trade_id);
        if !self.seen.insert(dedupe_key) {
            return Ok(None);
        }
        validate_input(&input)?;

        let mut reference_sample_count = 0;
        let mut reference_quantile_usdt = None;
        let (classification, reason) = match input.source {
            LargeTradeSourceV1::OfficialBlock => (
                LargeTradeClassV1::OfficialBlock,
                LargeTradeReasonV1::OfficialBlockSource,
            ),
            LargeTradeSourceV1::PublicTrade => {
                if self
                    .latest_public_trade_time_ms
                    .is_some_and(|latest| input.trade_time_ms < latest)
                {
                    (
                        LargeTradeClassV1::Unresolved,
                        LargeTradeReasonV1::OutOfOrderPublicTrade,
                    )
                } else if let Some(bucket) =
                    reference_bucket(&input, self.policy.moneyness_band_bps)
                {
                    self.latest_public_trade_time_ms = Some(input.trade_time_ms);
                    let history = self.histories.entry(bucket).or_default();
                    let cutoff = input
                        .trade_time_ms
                        .saturating_sub(self.policy.reference_lookback_ms);
                    while history.front().is_some_and(|(time, _)| *time < cutoff) {
                        history.pop_front();
                    }
                    reference_sample_count = history.len();
                    reference_quantile_usdt = quantile(history, self.policy.quantile);
                    let result = if input.premium_notional < self.policy.absolute_floor_usdt {
                        (
                            LargeTradeClassV1::Ordinary,
                            LargeTradeReasonV1::BelowAbsoluteFloor,
                        )
                    } else if history.len() < self.policy.minimum_reference_samples {
                        (
                            LargeTradeClassV1::Unresolved,
                            LargeTradeReasonV1::InsufficientReferenceHistory,
                        )
                    } else if input.premium_notional
                        >= reference_quantile_usdt.unwrap_or(f64::INFINITY)
                    {
                        (
                            LargeTradeClassV1::EmpiricalLarge,
                            LargeTradeReasonV1::MeetsAbsoluteAndQuantileThresholds,
                        )
                    } else {
                        (
                            LargeTradeClassV1::Ordinary,
                            LargeTradeReasonV1::BelowRollingQuantile,
                        )
                    };
                    history.push_back((input.trade_time_ms, input.premium_notional));
                    while history.len() > self.policy.maximum_reference_samples_per_bucket {
                        history.pop_front();
                    }
                    result
                } else {
                    (
                        LargeTradeClassV1::Unresolved,
                        LargeTradeReasonV1::MissingMoneynessContext,
                    )
                }
            }
        };

        let row = BtcOptionTradeV1 {
            schema_version: BTC_OPTION_TRADE_SCHEMA_V1.into(),
            source: input.source,
            exchange_id: input.exchange_id,
            trade_id: input.trade_id,
            symbol: input.symbol,
            trade_time_ms: input.trade_time_ms,
            event_time_ms: input.event_time_ms,
            received_time_ms: input.received_time_ms,
            price: input.price,
            signed_quantity: input.signed_quantity,
            premium_notional_usdt: input.premium_notional,
            side: input.side,
            option_type: input.option_type,
            expiry_ms: input.expiry_ms,
            strike: input.strike,
            underlying_price: input.underlying_price,
            delta: input.delta,
            classification,
            reason,
            reference_sample_count,
            reference_quantile_usdt,
        };
        row.validate()?;
        Ok(Some(row))
    }
}

fn validate_input(input: &BtcOptionTradeInputV1) -> anyhow::Result<()> {
    ensure!(input.symbol.starts_with("BTC-"), "non-BTC option trade");
    ensure!(
        input.trade_time_ms >= 0
            && input
                .received_time_ms
                .saturating_add(MAX_EXCHANGE_CLOCK_SKEW_MS)
                >= input.trade_time_ms,
        "invalid option trade clocks"
    );
    ensure!(
        input.event_time_ms.is_none_or(|event| {
            event >= input.trade_time_ms
                && event
                    <= input
                        .received_time_ms
                        .saturating_add(MAX_EXCHANGE_CLOCK_SKEW_MS)
        }),
        "invalid option trade event clock"
    );
    ensure!(
        input.price.is_finite() && input.price > 0.0,
        "invalid option trade price"
    );
    ensure!(
        input.signed_quantity.is_finite() && input.signed_quantity != 0.0,
        "invalid option trade quantity"
    );
    ensure!(
        input.premium_notional.is_finite() && input.premium_notional >= 0.0,
        "invalid option premium notional"
    );
    ensure!(
        input.side.is_none_or(|side| matches!(side, -1 | 1)),
        "invalid option trade side"
    );
    ensure!(
        input.expiry_ms > input.trade_time_ms,
        "expired option trade"
    );
    ensure!(
        input.strike.is_finite() && input.strike > 0.0,
        "invalid option strike"
    );
    ensure!(
        input
            .underlying_price
            .is_none_or(|value| value.is_finite() && value > 0.0),
        "invalid option underlying price"
    );
    ensure!(
        input.delta.is_none_or(f64::is_finite),
        "invalid option delta"
    );
    Ok(())
}

fn reference_bucket(
    input: &BtcOptionTradeInputV1,
    moneyness_band_bps: f64,
) -> Option<ReferenceBucket> {
    let underlying = input.underlying_price?;
    let absolute_log_moneyness_bps = (input.strike / underlying).ln().abs() * 10_000.0;
    if !absolute_log_moneyness_bps.is_finite() {
        return None;
    }
    Some(ReferenceBucket {
        option_type: input.option_type.into(),
        expiry_ms: input.expiry_ms,
        moneyness_band: (absolute_log_moneyness_bps / moneyness_band_bps).floor() as i32,
    })
}

fn quantile(history: &VecDeque<(i64, f64)>, q: f64) -> Option<f64> {
    if history.is_empty() {
        return None;
    }
    let mut values = history.iter().map(|(_, value)| *value).collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    let rank = ((q * values.len() as f64).ceil() as usize).saturating_sub(1);
    values.get(rank.min(values.len() - 1)).copied()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionLargeTradeWindowV1 {
    pub schema_version: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub raw_trade_count: u64,
    pub unresolved_trade_count: u64,
    pub official_block_count: u64,
    pub empirical_large_count: u64,
    pub call_buy_count: u64,
    pub call_sell_count: u64,
    pub put_buy_count: u64,
    pub put_sell_count: u64,
    pub unresolved_side_count: u64,
    pub large_premium_notional_usdt: f64,
    pub signed_delta_notional_usdt: Option<f64>,
    pub missing_delta_count: u64,
}

impl BtcOptionLargeTradeWindowV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == BTC_OPTION_LARGE_TRADE_WINDOW_SCHEMA_V1,
            "unsupported large-trade window schema"
        );
        ensure!(
            self.window_start_ms >= 0
                && self.window_end_ms - self.window_start_ms == TEN_MINUTES_MS,
            "invalid large-trade window"
        );
        ensure!(
            self.large_premium_notional_usdt.is_finite() && self.large_premium_notional_usdt >= 0.0,
            "invalid large-trade premium total"
        );
        ensure!(
            self.signed_delta_notional_usdt.is_none_or(f64::is_finite),
            "invalid delta notional total"
        );
        Ok(())
    }
}

pub struct LargeTradeWindowAccumulatorV1 {
    settlement_lateness_ms: i64,
    windows: BTreeMap<i64, BtcOptionLargeTradeWindowV1>,
}

impl LargeTradeWindowAccumulatorV1 {
    pub fn new(settlement_lateness_ms: i64) -> anyhow::Result<Self> {
        ensure!(
            settlement_lateness_ms >= 0,
            "invalid large-trade settlement lateness"
        );
        Ok(Self {
            settlement_lateness_ms,
            windows: BTreeMap::new(),
        })
    }

    pub fn observe(&mut self, trade: &BtcOptionTradeV1) -> anyhow::Result<()> {
        trade.validate()?;
        let start = trade.trade_time_ms.div_euclid(TEN_MINUTES_MS) * TEN_MINUTES_MS;
        let window = self
            .windows
            .entry(start)
            .or_insert_with(|| empty_window(start));
        window.raw_trade_count += 1;
        if trade.classification == LargeTradeClassV1::Unresolved {
            window.unresolved_trade_count += 1;
        }
        match trade.classification {
            LargeTradeClassV1::OfficialBlock => window.official_block_count += 1,
            LargeTradeClassV1::EmpiricalLarge => window.empirical_large_count += 1,
            LargeTradeClassV1::Ordinary | LargeTradeClassV1::Unresolved => return Ok(()),
        }
        window.large_premium_notional_usdt += trade.premium_notional_usdt;
        match (trade.option_type, trade.side) {
            (OptionTypeV1::Call, Some(1)) => window.call_buy_count += 1,
            (OptionTypeV1::Call, Some(-1)) => window.call_sell_count += 1,
            (OptionTypeV1::Put, Some(1)) => window.put_buy_count += 1,
            (OptionTypeV1::Put, Some(-1)) => window.put_sell_count += 1,
            (_, None) => window.unresolved_side_count += 1,
            (_, Some(_)) => unreachable!("validated side"),
        }
        if let (Some(side), Some(delta), Some(underlying)) =
            (trade.side, trade.delta, trade.underlying_price)
        {
            let contribution = side as f64 * trade.signed_quantity.abs() * delta * underlying;
            window.signed_delta_notional_usdt =
                Some(window.signed_delta_notional_usdt.unwrap_or(0.0) + contribution);
        } else {
            window.missing_delta_count += 1;
        }
        Ok(())
    }

    pub fn snapshot_for_time(&self, now_ms: i64) -> anyhow::Result<BtcOptionLargeTradeWindowV1> {
        ensure!(now_ms >= 0, "invalid large-trade snapshot time");
        let start = now_ms.div_euclid(TEN_MINUTES_MS) * TEN_MINUTES_MS;
        Ok(self
            .windows
            .get(&start)
            .cloned()
            .unwrap_or_else(|| empty_window(start)))
    }

    pub fn finalize_ready(
        &mut self,
        now_ms: i64,
    ) -> anyhow::Result<Vec<BtcOptionLargeTradeWindowV1>> {
        ensure!(now_ms >= 0, "invalid large-trade finalization time");
        let ready_keys = self
            .windows
            .iter()
            .take_while(|(_, window)| {
                window
                    .window_end_ms
                    .saturating_add(self.settlement_lateness_ms)
                    <= now_ms
            })
            .map(|(start, _)| *start)
            .collect::<Vec<_>>();
        let mut ready = Vec::with_capacity(ready_keys.len());
        for key in ready_keys {
            let window = self.windows.remove(&key).expect("ready window exists");
            window.validate()?;
            ready.push(window);
        }
        Ok(ready)
    }
}

fn empty_window(start: i64) -> BtcOptionLargeTradeWindowV1 {
    BtcOptionLargeTradeWindowV1 {
        schema_version: BTC_OPTION_LARGE_TRADE_WINDOW_SCHEMA_V1.into(),
        window_start_ms: start,
        window_end_ms: start + TEN_MINUTES_MS,
        raw_trade_count: 0,
        unresolved_trade_count: 0,
        official_block_count: 0,
        empirical_large_count: 0,
        call_buy_count: 0,
        call_sell_count: 0,
        put_buy_count: 0,
        put_sell_count: 0,
        unresolved_side_count: 0,
        large_premium_notional_usdt: 0.0,
        signed_delta_notional_usdt: None,
        missing_delta_count: 0,
    }
}
