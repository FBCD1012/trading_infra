use std::collections::BTreeMap;

use anyhow::{Context, ensure};
use trading_infra::binance_options_rest::{
    OptionBlockTradeWire, OptionMarkWire, OptionOpenInterestWire, OptionTickerWire,
    OptionsExchangeInfo,
};
use trading_infra::binance_options_ws::OptionTradeWire;
use trading_infra::{
    deribit_options_rest::{
        DeribitOptionInstrumentWire, DeribitOptionSummaryWire, DeribitOptionTradeWire,
    },
    deribit_options_ws::DeribitOptionTickerWire,
};

use super::{
    BTC_OPTIONS_CONTRACT_SCHEMA_V1, BTC_OPTIONS_QUOTE_SCHEMA_V1, BtcOptionContractV1,
    BtcOptionQuoteV1, BtcOptionTradeInputV1, LargeTradeSourceV1, OptionTypeV1,
    analysis::{
        BtcOptionsPortraitV1, NearSpotExpiryChainV1, OptionsPortraitPolicyV1,
        build_options_portrait, derive_near_spot_chains,
    },
};

#[derive(Debug, Clone, PartialEq)]
pub struct BlockTradeNormalizationBatchV1 {
    pub trades: Vec<BtcOptionTradeInputV1>,
    pub ignored_unknown_contracts: usize,
}

pub struct BtcOptionsCollectorV1 {
    contracts: BTreeMap<String, BtcOptionContractV1>,
    quotes: BTreeMap<String, BtcOptionQuoteV1>,
    catalogue_time_ms: Option<i64>,
    policy: OptionsPortraitPolicyV1,
}

impl BtcOptionsCollectorV1 {
    pub fn new(max_quote_age_ms: i64) -> Self {
        Self {
            contracts: BTreeMap::new(),
            quotes: BTreeMap::new(),
            catalogue_time_ms: None,
            policy: OptionsPortraitPolicyV1 {
                max_quote_age_ms,
                ..Default::default()
            },
        }
    }

    pub fn contracts(&self) -> Vec<BtcOptionContractV1> {
        self.contracts.values().cloned().collect()
    }
    pub fn quotes(&self) -> Vec<BtcOptionQuoteV1> {
        self.quotes.values().cloned().collect()
    }
    pub fn catalogue_time_ms(&self) -> Option<i64> {
        self.catalogue_time_ms
    }

    pub fn replace_catalogue(&mut self, info: OptionsExchangeInfo) -> anyhow::Result<()> {
        let mut next = BTreeMap::new();
        for wire in info.contracts {
            let option_type = match wire.option_side.as_str() {
                "CALL" => OptionTypeV1::Call,
                "PUT" => OptionTypeV1::Put,
                other => anyhow::bail!("unsupported option side {other}"),
            };
            let contract = BtcOptionContractV1 {
                schema_version: BTC_OPTIONS_CONTRACT_SCHEMA_V1.into(),
                symbol: wire.symbol.clone(),
                underlying: wire.underlying,
                expiry_ms: wire.expiry_time_ms,
                strike: wire.strike_price,
                option_type,
                status: "TRADING".into(),
            };
            contract.validate()?;
            next.insert(wire.symbol, contract);
        }
        ensure!(!next.is_empty(), "BTC options catalogue is empty");
        self.quotes.retain(|symbol, _| next.contains_key(symbol));
        self.contracts = next;
        self.catalogue_time_ms = Some(info.exchange_time_ms);
        Ok(())
    }

    pub fn replace_deribit_catalogue(
        &mut self,
        observed_at_ms: i64,
        rows: Vec<DeribitOptionInstrumentWire>,
    ) -> anyhow::Result<()> {
        ensure!(observed_at_ms >= 0, "invalid Deribit catalogue time");
        let contracts = rows
            .into_iter()
            .map(|row| {
                let option_side = match row.option_type.as_str() {
                    "call" => "CALL",
                    "put" => "PUT",
                    other => anyhow::bail!("unsupported Deribit option side {other}"),
                };
                Ok(trading_infra::binance_options_rest::OptionContractWire {
                    symbol: row.instrument_name,
                    expiry_time_ms: row.expiration_timestamp,
                    strike_price: row.strike,
                    option_side: option_side.into(),
                    underlying: "BTC-USD".into(),
                    quote_asset: "BTC".into(),
                    contract_type: Some("DERIBIT_OPTION".into()),
                    underlying_type: Some("INDEX".into()),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        self.replace_catalogue(OptionsExchangeInfo {
            exchange_time_ms: observed_at_ms,
            contracts,
        })
    }

    pub fn merge_marks(&mut self, rows: Vec<OptionMarkWire>) -> anyhow::Result<()> {
        for row in rows {
            if !self.contracts.contains_key(&row.symbol) {
                continue;
            }
            let quote = self.quote_mut(&row.symbol, row.observed_at_ms);
            quote.event_time_ms = quote.event_time_ms.max(row.observed_at_ms);
            quote.received_time_ms = quote.received_time_ms.max(row.observed_at_ms);
            quote.mark_price = row.mark_price;
            quote.bid_iv = row.bid_iv;
            quote.ask_iv = row.ask_iv;
            quote.mark_iv = row.mark_iv;
            quote.delta = row.delta;
            quote.gamma = row.gamma;
            quote.theta = row.theta;
            quote.vega = row.vega;
            quote.validate()?;
        }
        Ok(())
    }

    pub fn merge_tickers(&mut self, rows: Vec<OptionTickerWire>) -> anyhow::Result<()> {
        for row in rows {
            if !self.contracts.contains_key(&row.symbol) {
                continue;
            }
            let quote = self.quote_mut(&row.symbol, row.observed_at_ms);
            quote.event_time_ms = quote.event_time_ms.max(row.observed_at_ms);
            quote.received_time_ms = quote.received_time_ms.max(row.observed_at_ms);
            quote.underlying_price = row.underlying_price;
            quote.bid_price = row.bid_price;
            quote.ask_price = row.ask_price;
            quote.volume = row.volume;
            quote.validate()?;
        }
        Ok(())
    }

    pub fn merge_open_interest(&mut self, rows: Vec<OptionOpenInterestWire>) -> anyhow::Result<()> {
        for row in rows {
            if !self.contracts.contains_key(&row.symbol) {
                continue;
            }
            let quote = self.quote_mut(&row.symbol, row.observed_at_ms);
            quote.event_time_ms = quote.event_time_ms.max(row.observed_at_ms);
            quote.received_time_ms = quote.received_time_ms.max(row.observed_at_ms);
            quote.open_interest = Some(row.open_interest);
            quote.validate()?;
        }
        Ok(())
    }

    pub fn merge_deribit_summaries(
        &mut self,
        rows: Vec<DeribitOptionSummaryWire>,
    ) -> anyhow::Result<()> {
        for row in rows {
            if !self.contracts.contains_key(&row.instrument_name) {
                continue;
            }
            let quote = self.quote_mut(&row.instrument_name, row.exchange_time_ms);
            quote.event_time_ms = quote.event_time_ms.max(row.exchange_time_ms);
            quote.received_time_ms = quote.received_time_ms.max(row.received_time_ms);
            quote.underlying_price = row.underlying_price;
            quote.mark_price = row.mark_price;
            quote.bid_price = row.bid_price;
            quote.ask_price = row.ask_price;
            quote.mark_iv = row.mark_iv;
            quote.delta = row.delta;
            quote.gamma = row.gamma;
            quote.theta = row.theta;
            quote.vega = row.vega;
            quote.open_interest = row.open_interest;
            quote.volume = row.volume;
            quote.validate()?;
        }
        Ok(())
    }

    pub fn merge_deribit_ticker(&mut self, row: DeribitOptionTickerWire) -> anyhow::Result<()> {
        if !self.contracts.contains_key(&row.instrument_name) {
            return Ok(());
        }
        let quote = self.quote_mut(&row.instrument_name, row.exchange_time_ms);
        quote.event_time_ms = quote.event_time_ms.max(row.exchange_time_ms);
        quote.received_time_ms = quote.received_time_ms.max(row.received_time_ms);
        quote.underlying_price = row.underlying_price;
        quote.mark_price = row.mark_price;
        quote.bid_price = row.bid_price;
        quote.bid_quantity = row.bid_quantity;
        quote.ask_price = row.ask_price;
        quote.ask_quantity = row.ask_quantity;
        quote.mark_iv = row.mark_iv;
        quote.delta = row.delta;
        quote.gamma = row.gamma;
        quote.theta = row.theta;
        quote.vega = row.vega;
        quote.open_interest = row.open_interest;
        quote.volume = row.volume;
        quote.validate()
    }

    pub fn portrait(&self, observed_at_ms: i64) -> anyhow::Result<BtcOptionsPortraitV1> {
        ensure!(
            self.catalogue_time_ms.is_some(),
            "BTC options catalogue not loaded"
        );
        build_options_portrait(
            &self.contracts.values().cloned().collect::<Vec<_>>(),
            &self.quotes.values().cloned().collect::<Vec<_>>(),
            observed_at_ms,
            self.policy,
        )
        .context("failed to derive BTC options portrait")
    }

    pub fn near_spot_chains(
        &self,
        observed_at_ms: i64,
        expiries: usize,
        strikes_per_side: usize,
    ) -> anyhow::Result<Vec<NearSpotExpiryChainV1>> {
        ensure!(
            self.catalogue_time_ms.is_some(),
            "BTC options catalogue not loaded"
        );
        derive_near_spot_chains(
            &self.contracts.values().cloned().collect::<Vec<_>>(),
            &self.quotes.values().cloned().collect::<Vec<_>>(),
            observed_at_ms,
            self.policy,
            expiries,
            strikes_per_side,
        )
        .context("failed to derive BTC near-spot option chains")
    }

    pub fn normalize_public_trade(
        &self,
        row: OptionTradeWire,
        received_time_ms: i64,
    ) -> anyhow::Result<BtcOptionTradeInputV1> {
        let (option_type, expiry_ms, strike, underlying_price, delta) =
            self.trade_context(&row.symbol, row.trade_time_ms)?;
        let side = parse_trade_side(row.direction.as_deref(), row.quantity);
        let source = match row.trade_type.as_deref() {
            Some("BLOCK") => LargeTradeSourceV1::OfficialBlock,
            Some("MARKET") | None => LargeTradeSourceV1::PublicTrade,
            Some(other) => anyhow::bail!("unsupported BTC option trade type {other}"),
        };
        Ok(BtcOptionTradeInputV1 {
            source,
            exchange_id: row.trade_id,
            trade_id: row.trade_id,
            symbol: row.symbol,
            trade_time_ms: row.trade_time_ms,
            event_time_ms: Some(row.event_time_ms),
            received_time_ms,
            price: row.price,
            signed_quantity: row.quantity,
            premium_notional: row.price * row.quantity.abs(),
            side,
            option_type,
            expiry_ms,
            strike,
            underlying_price,
            delta,
        })
    }

    pub fn normalize_block_trade(
        &self,
        row: OptionBlockTradeWire,
    ) -> anyhow::Result<BtcOptionTradeInputV1> {
        let (option_type, expiry_ms, strike, underlying_price, delta) =
            self.trade_context(&row.symbol, row.trade_time_ms)?;
        Ok(BtcOptionTradeInputV1 {
            source: LargeTradeSourceV1::OfficialBlock,
            exchange_id: row.id,
            trade_id: row.trade_id,
            symbol: row.symbol,
            trade_time_ms: row.trade_time_ms,
            event_time_ms: None,
            received_time_ms: row.received_time_ms,
            price: row.price,
            signed_quantity: row.quantity,
            premium_notional: row.quote_quantity.abs(),
            side: Some(row.side),
            option_type,
            expiry_ms,
            strike,
            underlying_price,
            delta,
        })
    }

    pub fn normalize_deribit_trade(
        &self,
        row: DeribitOptionTradeWire,
    ) -> anyhow::Result<BtcOptionTradeInputV1> {
        let (option_type, expiry_ms, strike, quote_underlying, delta) =
            self.trade_context(&row.instrument_name, row.timestamp_ms)?;
        let underlying_price = row.index_price.or(quote_underlying).context(
            "Deribit option trade has no causal index price for USD premium normalization",
        )?;
        ensure!(
            underlying_price.is_finite() && underlying_price > 0.0,
            "invalid Deribit trade index price"
        );
        let side = match row.direction.as_str() {
            "buy" => 1,
            "sell" => -1,
            other => anyhow::bail!("unsupported Deribit trade direction {other}"),
        };
        let signed_quantity = row.amount * f64::from(side);
        Ok(BtcOptionTradeInputV1 {
            source: if row.block_trade_id.is_some() {
                LargeTradeSourceV1::OfficialBlock
            } else {
                LargeTradeSourceV1::PublicTrade
            },
            exchange_id: row.trade_seq,
            trade_id: row.trade_seq,
            symbol: row.instrument_name,
            trade_time_ms: row.timestamp_ms,
            event_time_ms: Some(row.timestamp_ms),
            received_time_ms: row.received_time_ms,
            price: row.price,
            signed_quantity,
            premium_notional: row.price * row.amount * underlying_price,
            side: Some(side),
            option_type,
            expiry_ms,
            strike,
            underlying_price: Some(underlying_price),
            delta,
        })
    }

    pub fn normalize_block_trade_batch(
        &self,
        rows: Vec<OptionBlockTradeWire>,
    ) -> BlockTradeNormalizationBatchV1 {
        let mut trades = Vec::with_capacity(rows.len());
        let mut ignored_unknown_contracts = 0usize;
        for row in rows {
            match self.normalize_block_trade(row) {
                Ok(trade) => trades.push(trade),
                Err(_) => ignored_unknown_contracts += 1,
            }
        }
        BlockTradeNormalizationBatchV1 {
            trades,
            ignored_unknown_contracts,
        }
    }

    fn trade_context(
        &self,
        symbol: &str,
        trade_time_ms: i64,
    ) -> anyhow::Result<(OptionTypeV1, i64, f64, Option<f64>, Option<f64>)> {
        let contract = self
            .contracts
            .get(symbol)
            .with_context(|| format!("unknown BTC option contract {symbol}"))?;
        let causal_quote = self
            .quotes
            .get(symbol)
            .filter(|quote| quote.event_time_ms <= trade_time_ms);
        Ok((
            contract.option_type,
            contract.expiry_ms,
            contract.strike,
            causal_quote.and_then(|quote| quote.underlying_price),
            causal_quote.and_then(|quote| quote.delta),
        ))
    }

    fn quote_mut(&mut self, symbol: &str, observed_at_ms: i64) -> &mut BtcOptionQuoteV1 {
        self.quotes
            .entry(symbol.to_string())
            .or_insert_with(|| BtcOptionQuoteV1 {
                schema_version: BTC_OPTIONS_QUOTE_SCHEMA_V1.into(),
                symbol: symbol.into(),
                event_time_ms: observed_at_ms,
                received_time_ms: observed_at_ms,
                underlying_price: None,
                mark_price: None,
                bid_price: None,
                bid_quantity: None,
                ask_price: None,
                ask_quantity: None,
                mark_iv: None,
                bid_iv: None,
                ask_iv: None,
                delta: None,
                gamma: None,
                theta: None,
                vega: None,
                open_interest: None,
                volume: None,
            })
    }
}

fn parse_trade_side(direction: Option<&str>, signed_quantity: f64) -> Option<i8> {
    match direction
        .map(str::trim)
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("1" | "+1" | "BUY") => Some(1),
        Some("-1" | "SELL") => Some(-1),
        _ if signed_quantity > 0.0 => Some(1),
        _ if signed_quantity < 0.0 => Some(-1),
        _ => None,
    }
}
