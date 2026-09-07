use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
};

use anyhow::{Context, ensure};
use chrono::{TimeZone, Utc};
use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use trading_infra::{
    liquidity_wall_storage::available_space_bytes,
    storage::{atomic_json, jsonl},
};

use super::{
    BtcOptionContractV1, BtcOptionLargeTradeWindowV1, BtcOptionQuoteV1, BtcOptionTradeV1,
    LargeTradeClassV1, analysis::BtcOptionsPortraitV1,
};

const RECORDER_STATE_SCHEMA_V1: &str = "btc_options_recorder_state.v1";

#[derive(Debug, Clone)]
pub struct BtcOptionsRecorderConfig {
    pub root: PathBuf,
    pub venue: String,
    pub run_id: String,
    pub config_hash: String,
    pub minimum_free_bytes: u64,
    pub available_bytes_override: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionsRecorderStateV1 {
    pub schema_version: String,
    pub run_id: String,
    pub config_hash: String,
    #[serde(default)]
    pub venue: String,
    pub catalogue_time_ms: Option<i64>,
    pub portrait_rows: u64,
    pub raw_quote_rows: u64,
    #[serde(default)]
    pub raw_trade_rows: u64,
    #[serde(default)]
    pub official_block_rows: u64,
    #[serde(default)]
    pub empirical_large_trade_rows: u64,
    #[serde(default)]
    pub large_trade_window_rows: u64,
    #[serde(default)]
    pub trade_high_watermarks: BTreeMap<String, u64>,
    pub persistence_paused_low_disk: bool,
}

#[derive(Serialize)]
struct CatalogueEnvelope<'a> {
    schema_version: &'static str,
    run_id: &'a str,
    config_hash: &'a str,
    venue: &'a str,
    exchange_time_ms: i64,
    contracts: &'a [BtcOptionContractV1],
}

pub struct BtcOptionsRecorder {
    config: BtcOptionsRecorderConfig,
    state: BtcOptionsRecorderStateV1,
}

impl BtcOptionsRecorder {
    pub fn open(config: BtcOptionsRecorderConfig) -> anyhow::Result<Self> {
        ensure!(!config.venue.trim().is_empty(), "empty options venue");
        ensure!(!config.run_id.trim().is_empty(), "empty options run ID");
        ensure!(
            !config.config_hash.trim().is_empty(),
            "empty options config hash"
        );
        let state_path = config.root.join("recorder_state.v1.json");
        let state = if state_path.exists() {
            let mut state: BtcOptionsRecorderStateV1 = atomic_json::read(&state_path)?;
            ensure!(
                state.schema_version == RECORDER_STATE_SCHEMA_V1,
                "unsupported options recorder state"
            );
            ensure!(
                state.run_id == config.run_id && state.config_hash == config.config_hash,
                "options recorder identity changed"
            );
            if state.venue.is_empty() {
                state.venue = config.venue.clone();
            }
            ensure!(
                state.venue == config.venue,
                "options recorder venue changed"
            );
            state
        } else {
            BtcOptionsRecorderStateV1 {
                schema_version: RECORDER_STATE_SCHEMA_V1.into(),
                run_id: config.run_id.clone(),
                config_hash: config.config_hash.clone(),
                venue: config.venue.clone(),
                ..Default::default()
            }
        };
        Ok(Self { config, state })
    }

    pub fn state(&self) -> &BtcOptionsRecorderStateV1 {
        &self.state
    }

    pub fn is_trade_new(&self, trade: &BtcOptionTradeV1) -> bool {
        let key = trade_watermark_key(trade);
        let cursor = trade_cursor_id(trade);
        self.state
            .trade_high_watermarks
            .get(&key)
            .is_none_or(|seen| cursor > *seen)
    }

    pub fn replace_catalogue(
        &mut self,
        exchange_time_ms: i64,
        contracts: &[BtcOptionContractV1],
    ) -> anyhow::Result<()> {
        for contract in contracts {
            contract.validate()?;
        }
        atomic_json::write_pretty_durable(
            &self.config.root.join("catalogue.v1.json"),
            &CatalogueEnvelope {
                schema_version: "btc_options_catalogue.v1",
                run_id: &self.config.run_id,
                config_hash: &self.config.config_hash,
                venue: &self.config.venue,
                exchange_time_ms,
                contracts,
            },
        )?;
        self.state.catalogue_time_ms = Some(exchange_time_ms);
        self.persist_state()
    }

    pub fn append_portrait(&mut self, portrait: &BtcOptionsPortraitV1) -> anyhow::Result<bool> {
        if !self.can_persist()? {
            return Ok(false);
        }
        jsonl::append_durable(self.config.root.join("portraits.v1.jsonl"), portrait)?;
        self.state.portrait_rows += 1;
        self.persist_state()?;
        Ok(true)
    }

    pub fn append_quotes(&mut self, quotes: &[BtcOptionQuoteV1]) -> anyhow::Result<bool> {
        if quotes.is_empty() {
            return Ok(true);
        }
        if !self.can_persist()? {
            return Ok(false);
        }
        for quote in quotes {
            quote.validate()?;
        }
        let hour = Utc
            .timestamp_millis_opt(quotes[0].event_time_ms)
            .single()
            .context("invalid option quote timestamp")?
            .format("%Y%m%dT%H");
        let path = self
            .config
            .root
            .join("raw")
            .join(format!("btc_options_quotes_{hour}.v1.jsonl.gz"));
        fs::create_dir_all(path.parent().expect("raw parent"))?;
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let mut gzip = GzEncoder::new(file, Compression::default());
        for quote in quotes {
            serde_json::to_writer(&mut gzip, quote)?;
            gzip.write_all(b"\n")?;
        }
        gzip.finish()?.sync_all()?;
        self.state.raw_quote_rows += quotes.len() as u64;
        self.persist_state()?;
        Ok(true)
    }

    pub fn append_trades(&mut self, trades: &[BtcOptionTradeV1]) -> anyhow::Result<bool> {
        if trades.is_empty() {
            return Ok(true);
        }
        if !self.can_persist()? {
            return Ok(false);
        }
        let mut appended = 0_u64;
        for trade in trades {
            trade.validate()?;
            if !self.is_trade_new(trade) {
                continue;
            }
            let hour = Utc
                .timestamp_millis_opt(trade.trade_time_ms)
                .single()
                .context("invalid option trade timestamp")?
                .format("%Y%m%dT%H");
            let path = self
                .config
                .root
                .join("raw/trades")
                .join(format!("btc_options_trades_{hour}.v1.jsonl.gz"));
            fs::create_dir_all(path.parent().expect("trade parent"))?;
            let file = OpenOptions::new().create(true).append(true).open(&path)?;
            let mut gzip = GzEncoder::new(file, Compression::default());
            serde_json::to_writer(&mut gzip, trade)?;
            gzip.write_all(b"\n")?;
            gzip.finish()?.sync_all()?;
            self.state.raw_trade_rows += 1;
            match trade.classification {
                LargeTradeClassV1::OfficialBlock => self.state.official_block_rows += 1,
                LargeTradeClassV1::EmpiricalLarge => self.state.empirical_large_trade_rows += 1,
                LargeTradeClassV1::Ordinary | LargeTradeClassV1::Unresolved => {}
            }
            self.state
                .trade_high_watermarks
                .insert(trade_watermark_key(trade), trade_cursor_id(trade));
            appended += 1;
        }
        if appended > 0 {
            self.persist_state()?;
        }
        Ok(true)
    }

    pub fn append_large_trade_window(
        &mut self,
        window: &BtcOptionLargeTradeWindowV1,
    ) -> anyhow::Result<bool> {
        if !self.can_persist()? {
            return Ok(false);
        }
        window.validate()?;
        jsonl::append_durable(
            self.config.root.join("large_trade_windows.v1.jsonl"),
            window,
        )?;
        self.state.large_trade_window_rows += 1;
        self.persist_state()?;
        Ok(true)
    }

    fn can_persist(&mut self) -> anyhow::Result<bool> {
        let available = self
            .config
            .available_bytes_override
            .unwrap_or(available_space_bytes(&self.config.root)?);
        self.state.persistence_paused_low_disk = available < self.config.minimum_free_bytes;
        if self.state.persistence_paused_low_disk {
            self.persist_state()?;
        }
        Ok(!self.state.persistence_paused_low_disk)
    }

    fn persist_state(&self) -> anyhow::Result<()> {
        atomic_json::write_pretty_durable(
            &self.config.root.join("recorder_state.v1.json"),
            &self.state,
        )
        .with_context(|| {
            format!(
                "failed to persist BTC options state under {}",
                self.config.root.display()
            )
        })
    }
}

fn trade_watermark_key(trade: &BtcOptionTradeV1) -> String {
    trade.symbol.clone()
}

fn trade_cursor_id(trade: &BtcOptionTradeV1) -> u64 {
    trade.trade_id
}
