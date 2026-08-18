use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::ensure;

use crate::crowd_entry::{
    monte_carlo_input::MonteCarloInputV1, trade_reservoir::TradeReservoirDiagnosticsV1,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const MONTE_CARLO_INPUT_AUDIT_SCHEMA_VERSION: &str = "crowd_entry_monte_carlo_input.v1";
pub const MONTE_CARLO_INPUT_AUDIT_CSV_HEADER: &str = "schema_version,contract_id,forecast_id,signal_ts_ms,window_start_ms,target_ts_ms,observed_at_ms,trade_count,residual_count,buy_count,sell_count,buy_quantity,sell_quantity,history_span_ms,newest_trade_age_ms,visible_bid_depth_qty,visible_ask_depth_qty,aggressive_buy_qty_10s,aggressive_sell_qty_10s,aggressive_buy_qty_60s,aggressive_sell_qty_60s,oi_available,input_fingerprint,diagnostics_json";

#[derive(Debug, Clone, PartialEq)]
pub struct MonteCarloInputAuditCsvRow {
    contract_id: String,
    input_fingerprint: String,
    fields: Vec<String>,
}

impl MonteCarloInputAuditCsvRow {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        contract_id: &str,
        forecast_id: &str,
        signal_ts_ms: i64,
        window_start_ms: i64,
        target_ts_ms: i64,
        input: &MonteCarloInputV1,
        diagnostics: &TradeReservoirDiagnosticsV1,
        oi_available: bool,
    ) -> anyhow::Result<Self> {
        ensure!(
            !contract_id.trim().is_empty(),
            "input audit contract ID is empty"
        );
        ensure!(
            !forecast_id.trim().is_empty(),
            "input audit forecast ID is empty"
        );
        ensure!(
            signal_ts_ms >= window_start_ms && target_ts_ms > signal_ts_ms,
            "invalid input audit contract timestamps"
        );
        ensure!(
            input.contract_id == contract_id,
            "input audit contract identity changed"
        );
        ensure!(
            input.target_ts_ms == target_ts_ms,
            "input audit target changed"
        );
        ensure!(
            input.recent_trades.len() == diagnostics.retained_trade_count,
            "input audit trade count does not match reservoir diagnostics"
        );
        ensure!(
            input.residual_returns_bps.len() == diagnostics.residual_count,
            "input audit residual count does not match reservoir diagnostics"
        );

        let input_fingerprint = stable_fingerprint(&serde_json::to_vec(input)?);
        let fields = vec![
            MONTE_CARLO_INPUT_AUDIT_SCHEMA_VERSION.to_owned(),
            contract_id.to_owned(),
            forecast_id.to_owned(),
            signal_ts_ms.to_string(),
            window_start_ms.to_string(),
            target_ts_ms.to_string(),
            input.observed_at_ms.to_string(),
            input.recent_trades.len().to_string(),
            input.residual_returns_bps.len().to_string(),
            diagnostics.aggressive_buy_count.to_string(),
            diagnostics.aggressive_sell_count.to_string(),
            diagnostics.aggressive_buy_quantity.to_string(),
            diagnostics.aggressive_sell_quantity.to_string(),
            diagnostics.history_span_ms.to_string(),
            diagnostics
                .newest_trade_age_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            input.visible_bid_depth_qty.to_string(),
            input.visible_ask_depth_qty.to_string(),
            input.aggressive_buy_qty_10s.to_string(),
            input.aggressive_sell_qty_10s.to_string(),
            input.aggressive_buy_qty_60s.to_string(),
            input.aggressive_sell_qty_60s.to_string(),
            oi_available.to_string(),
            input_fingerprint.clone(),
            serde_json::to_string(diagnostics)?,
        ];
        Ok(Self {
            contract_id: contract_id.to_owned(),
            input_fingerprint,
            fields,
        })
    }

    #[cfg(test)]
    fn fields(&self) -> &[String] {
        &self.fields
    }

    #[cfg(test)]
    fn input_fingerprint(&self) -> &str {
        &self.input_fingerprint
    }
}

#[derive(Debug)]
pub struct MonteCarloInputAuditRecorder {
    path: PathBuf,
    delivered: HashSet<String>,
}

impl MonteCarloInputAuditRecorder {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        initialize_csv(
            &path,
            MONTE_CARLO_INPUT_AUDIT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_contract_ids(&path)?;
        Ok(Self { path, delivered })
    }

    pub fn append(&mut self, row: &MonteCarloInputAuditCsvRow) -> anyhow::Result<bool> {
        if self.delivered.contains(&row.contract_id) {
            return Ok(false);
        }
        append_csv_row(
            &self.path,
            MONTE_CARLO_INPUT_AUDIT_CSV_HEADER,
            &row.fields,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.delivered.insert(row.contract_id.clone());
        Ok(true)
    }
}

fn load_contract_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(index) = headers.iter().position(|field| field == "contract_id") else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(value) = fields.get(index).filter(|value| !value.is_empty()) {
            ids.insert(value.clone());
        }
    }
    Ok(ids)
}

fn stable_fingerprint(value: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in value {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;

    use crate::crowd_entry::{
        monte_carlo_input::{MonteCarloInputV1, MonteCarloTradeV1},
        trade_reservoir::TradeReservoirDiagnosticsV1,
    };

    use super::{
        MONTE_CARLO_INPUT_AUDIT_CSV_HEADER, MonteCarloInputAuditCsvRow,
        MonteCarloInputAuditRecorder,
    };

    fn temp_csv(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-mc-input-{label}-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn input() -> MonteCarloInputV1 {
        MonteCarloInputV1 {
            contract_id: "btc-10m:1200000:1800000".to_owned(),
            observed_at_ms: 1_500_000,
            target_ts_ms: 1_800_000,
            window_open_price: 100_000.0,
            signal_price: 100_010.0,
            recent_trades: vec![
                MonteCarloTradeV1 {
                    aggregate_trade_id: 1,
                    ts_ms: 1_499_000,
                    price: 100_000.0,
                    quantity: 1.5,
                    aggressive_buy: true,
                },
                MonteCarloTradeV1 {
                    aggregate_trade_id: 2,
                    ts_ms: 1_500_000,
                    price: 100_010.0,
                    quantity: 2.5,
                    aggressive_buy: false,
                },
            ],
            residual_returns_bps: vec![1.0],
            aggressive_buy_qty_10s: 12.0,
            aggressive_sell_qty_10s: 8.0,
            aggressive_buy_qty_60s: 60.0,
            aggressive_sell_qty_60s: 40.0,
            flow_windows: Vec::new(),
            price_change_60s_bps: Some(4.0),
            realized_volatility_60s_bps: None,
            realized_volatility_180s_bps: None,
            realized_volatility_600s_bps: None,
            visible_bid_depth_qty: 25.0,
            visible_ask_depth_qty: 20.0,
            bid_change_pct_30s: Some(3.0),
            ask_change_pct_30s: Some(-2.0),
            oi_change_pct: Some(0.01),
            blockers: Vec::new(),
        }
    }

    fn diagnostics() -> TradeReservoirDiagnosticsV1 {
        TradeReservoirDiagnosticsV1 {
            retained_trade_count: 2,
            residual_count: 1,
            aggressive_buy_count: 1,
            aggressive_sell_count: 1,
            aggressive_buy_quantity: 1.5,
            aggressive_sell_quantity: 2.5,
            history_span_ms: 1_000,
            newest_trade_age_ms: Some(0),
            duplicate_count: 7,
            invalid_rejection_count: 1,
            future_rejection_count: 2,
            identity_conflict_count: 3,
            expired_count: 4,
            capacity_eviction_count: 5,
        }
    }

    #[test]
    fn audit_recorder_is_idempotent_by_contract_across_restart() {
        let path = temp_csv("idempotent");
        let row = MonteCarloInputAuditCsvRow::new(
            "btc-10m:1200000:1800000",
            "forecast-v3:1200000:1800000",
            1_500_000,
            1_200_000,
            1_800_000,
            &input(),
            &diagnostics(),
            true,
        )
        .unwrap();
        let mut recorder = MonteCarloInputAuditRecorder::open(&path).unwrap();

        assert!(recorder.append(&row).unwrap());
        drop(recorder);
        let mut recorder = MonteCarloInputAuditRecorder::open(&path).unwrap();
        assert!(!recorder.append(&row).unwrap());

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(contents.lines().count(), 2);
        assert_eq!(
            contents.lines().next(),
            Some(MONTE_CARLO_INPUT_AUDIT_CSV_HEADER)
        );
        assert!(contents.contains("crowd_entry_monte_carlo_input.v1"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn audit_row_contains_input_counts_flows_depth_oi_and_diagnostics() {
        let row = MonteCarloInputAuditCsvRow::new(
            "btc-10m:1200000:1800000",
            "forecast-v3:1200000:1800000",
            1_500_000,
            1_200_000,
            1_800_000,
            &input(),
            &diagnostics(),
            true,
        )
        .unwrap();
        let fields = row.fields();
        let headers = MONTE_CARLO_INPUT_AUDIT_CSV_HEADER
            .split(',')
            .collect::<Vec<_>>();
        let value =
            |name: &str| fields[headers.iter().position(|field| *field == name).unwrap()].as_str();

        assert_eq!(value("trade_count"), "2");
        assert_eq!(value("residual_count"), "1");
        assert_eq!(value("buy_count"), "1");
        assert_eq!(value("sell_count"), "1");
        assert_eq!(value("history_span_ms"), "1000");
        assert_eq!(value("visible_bid_depth_qty"), "25");
        assert_eq!(value("aggressive_buy_qty_60s"), "60");
        assert_eq!(value("oi_available"), "true");
        assert!(!value("input_fingerprint").is_empty());
        assert!(value("diagnostics_json").contains("identity_conflict_count"));
    }

    #[test]
    fn input_fingerprint_is_stable_and_changes_with_input() {
        let first = MonteCarloInputAuditCsvRow::new(
            "btc-10m:1200000:1800000",
            "forecast-v3:1200000:1800000",
            1_500_000,
            1_200_000,
            1_800_000,
            &input(),
            &diagnostics(),
            true,
        )
        .unwrap();
        let second = MonteCarloInputAuditCsvRow::new(
            "btc-10m:1200000:1800000",
            "forecast-v3:1200000:1800000",
            1_500_000,
            1_200_000,
            1_800_000,
            &input(),
            &diagnostics(),
            true,
        )
        .unwrap();
        let mut changed_input = input();
        changed_input.visible_bid_depth_qty = 26.0;
        let changed = MonteCarloInputAuditCsvRow::new(
            "btc-10m:1200000:1800000",
            "forecast-v3:1200000:1800000",
            1_500_000,
            1_200_000,
            1_800_000,
            &changed_input,
            &diagnostics(),
            true,
        )
        .unwrap();

        assert_eq!(first.input_fingerprint(), second.input_fingerprint());
        assert_ne!(first.input_fingerprint(), changed.input_fingerprint());
    }
}
