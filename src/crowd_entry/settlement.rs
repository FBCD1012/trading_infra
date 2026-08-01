use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    app::csv_writer::{CsvHeaderPolicy, append_csv_row, prepare_csv_header},
    config::{Config, SettlementLane},
    crowd_entry::{
        forecast::{ForecastDirection, RegisteredForecast, window_start_ms, window_target_ms},
        recorder::normalize_path,
    },
    event_contract::{
        EventContractPayoff, EventOutcome, SETTLEMENT_PRICE_PROTOCOL, directional_outcome,
        up_contract_outcome,
    },
    settlement::{
        AdapterRegistry, DeliveryReceipt, Registration, SettlementAdapter,
        SettlementDispatchReport, SettlementDispatcher, SettlementEvidence, SettlementId,
        SettlementKernel, SettlementTaskDraft, SettlementTrade, SqliteSettlementStore,
        StoredSettlementResult, StoredSettlementTask,
    },
    types::MarketDirection,
};

pub const ADAPTER_VERSION: &str = "crowd_entry_forecast_adapter.v1";
pub const PAYLOAD_VERSION: &str = "crowd_entry_forecast_payload.v1";
pub const RESULT_VERSION: &str = "crowd_entry_forecast_result.v1";
pub const SETTLEMENT_SCHEMA_VERSION: &str = "crowd_entry_settlement.v1";
pub const INTENT_OBSERVATION_PROTOCOL: &str = "first-post-boundary-agg-trade-side.v1";

const SETTLEMENT_CSV_HEADER: &str = "schema_version,result_version,settlement_id,forecast_id,direction,signal_ts_ms,window_start_ms,target_ts_ms,actual_ts_ms,lag_ms,timely,outcome,entry_price,settlement_price,intent_observation_protocol,observed_aggressive_direction,intent_prediction_correct,event_direction,follow_result_r,fade_result_r,mfe_bps,mae_bps,price_protocol";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntrySettlementPayload {
    pub forecast_id: String,
    pub direction: ForecastDirection,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
    pub long_score: u8,
    pub short_score: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrowdEntrySettlementResult {
    pub schema_version: String,
    pub result_version: String,
    pub settlement_id: String,
    pub forecast_id: String,
    pub direction: ForecastDirection,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub lag_ms: i64,
    pub timely: bool,
    pub outcome: String,
    pub entry_price: f64,
    pub settlement_price: f64,
    pub intent_observation_protocol: String,
    pub observed_aggressive_direction: Option<ForecastDirection>,
    pub intent_prediction_correct: Option<bool>,
    pub event_direction: Option<String>,
    pub follow_result_r: Option<f64>,
    pub fade_result_r: Option<f64>,
    pub mfe_bps: Option<f64>,
    pub mae_bps: Option<f64>,
    pub price_protocol: String,
}

pub fn task_draft(
    registered: &RegisteredForecast,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft> {
    ensure!(
        registered.draft.target_ts_ms == window_target_ms(registered.draft.signal_ts_ms),
        "crowd-entry target is not the current wall-clock window boundary"
    );
    ensure!(
        registered.draft.window_start_ms == window_start_ms(registered.draft.signal_ts_ms),
        "crowd-entry window start does not match signal timestamp"
    );
    let forecast_id = registered.draft.forecast_id.as_str();
    let payload = CrowdEntrySettlementPayload {
        forecast_id: forecast_id.to_owned(),
        direction: registered.draft.direction,
        signal_ts_ms: registered.draft.signal_ts_ms,
        window_start_ms: registered.draft.window_start_ms,
        target_ts_ms: registered.draft.target_ts_ms,
        entry_price: registered.draft.entry_price,
        long_score: registered.draft.scores.long,
        short_score: registered.draft.scores.short,
    };
    Ok(SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, forecast_id)?,
        trace_id: format!("crowd-entry:{forecast_id}"),
        lane: SettlementLane::CrowdEntryForecast,
        adapter_version: ADAPTER_VERSION.to_owned(),
        payload_version: PAYLOAD_VERSION.to_owned(),
        payload_json: serde_json::to_value(payload)?,
        target_ts_ms: registered.draft.target_ts_ms,
        max_lag_ms,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
        track_extrema: true,
    })
}

pub fn resolve_crowd_entry_payload(
    payload: &CrowdEntrySettlementPayload,
    evidence: &SettlementEvidence,
) -> anyhow::Result<CrowdEntrySettlementResult> {
    let expected_id = SettlementId::new(SettlementLane::CrowdEntryForecast, &payload.forecast_id)?;
    ensure!(
        evidence.settlement_id == expected_id,
        "crowd-entry evidence does not match payload"
    );
    ensure!(
        evidence.target_ts_ms == payload.target_ts_ms,
        "crowd-entry evidence target does not match payload"
    );
    let expected_target = window_target_ms(payload.signal_ts_ms);
    ensure!(
        payload.target_ts_ms == expected_target,
        "crowd-entry payload target is not the wall-clock boundary"
    );

    let observed_aggressive_direction = evidence.aggressive_buy.map(|aggressive_buy| {
        if aggressive_buy {
            ForecastDirection::Long
        } else {
            ForecastDirection::Short
        }
    });
    let event_outcome =
        directional_event_outcome(payload.direction, payload.entry_price, evidence.price);
    let fade_outcome = directional_event_outcome(
        opposite(payload.direction),
        payload.entry_price,
        evidence.price,
    );
    let up_outcome = up_contract_outcome(payload.entry_price, evidence.price);
    let timely = evidence.timely;

    Ok(CrowdEntrySettlementResult {
        schema_version: SETTLEMENT_SCHEMA_VERSION.to_owned(),
        result_version: RESULT_VERSION.to_owned(),
        settlement_id: expected_id.as_str().to_owned(),
        forecast_id: payload.forecast_id.clone(),
        direction: payload.direction,
        signal_ts_ms: payload.signal_ts_ms,
        window_start_ms: payload.window_start_ms,
        target_ts_ms: payload.target_ts_ms,
        actual_ts_ms: evidence.actual_ts_ms,
        lag_ms: evidence.lag_ms,
        timely,
        outcome: if timely {
            event_outcome_label(event_outcome).to_owned()
        } else {
            "INVALID_LATE".to_owned()
        },
        entry_price: payload.entry_price,
        settlement_price: evidence.price,
        intent_observation_protocol: INTENT_OBSERVATION_PROTOCOL.to_owned(),
        observed_aggressive_direction: timely.then_some(observed_aggressive_direction).flatten(),
        intent_prediction_correct: timely
            .then(|| observed_aggressive_direction.map(|observed| observed == payload.direction))
            .flatten(),
        event_direction: timely.then(|| match up_outcome {
            EventOutcome::Win => "up".to_owned(),
            EventOutcome::Loss => "down".to_owned(),
            EventOutcome::Flat => "flat".to_owned(),
        }),
        follow_result_r: timely.then(|| EventContractPayoff::standard().realized_r(event_outcome)),
        fade_result_r: timely.then(|| EventContractPayoff::standard().realized_r(fade_outcome)),
        mfe_bps: favorable_extreme_bps(payload, evidence),
        mae_bps: adverse_extreme_bps(payload, evidence),
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
    })
}

fn directional_event_outcome(
    direction: ForecastDirection,
    entry_price: f64,
    settlement_price: f64,
) -> EventOutcome {
    directional_outcome(
        match direction {
            ForecastDirection::Long => MarketDirection::Long,
            ForecastDirection::Short => MarketDirection::Short,
        },
        entry_price,
        settlement_price,
    )
}

const fn opposite(direction: ForecastDirection) -> ForecastDirection {
    match direction {
        ForecastDirection::Long => ForecastDirection::Short,
        ForecastDirection::Short => ForecastDirection::Long,
    }
}

const fn event_outcome_label(outcome: EventOutcome) -> &'static str {
    match outcome {
        EventOutcome::Win => "WIN",
        EventOutcome::Loss => "LOSS",
        EventOutcome::Flat => "FLAT",
    }
}

fn favorable_extreme_bps(
    payload: &CrowdEntrySettlementPayload,
    evidence: &SettlementEvidence,
) -> Option<f64> {
    let price = match payload.direction {
        ForecastDirection::Long => evidence.high_price,
        ForecastDirection::Short => evidence.low_price,
    }?;
    directional_log_return_bps(payload.direction, payload.entry_price, price)
}

fn adverse_extreme_bps(
    payload: &CrowdEntrySettlementPayload,
    evidence: &SettlementEvidence,
) -> Option<f64> {
    let price = match payload.direction {
        ForecastDirection::Long => evidence.low_price,
        ForecastDirection::Short => evidence.high_price,
    }?;
    directional_log_return_bps(payload.direction, payload.entry_price, price)
}

fn directional_log_return_bps(
    direction: ForecastDirection,
    entry_price: f64,
    observed_price: f64,
) -> Option<f64> {
    if !entry_price.is_finite()
        || !observed_price.is_finite()
        || entry_price <= 0.0
        || observed_price <= 0.0
    {
        return None;
    }
    let raw = (observed_price / entry_price).ln() * 10_000.0;
    Some(match direction {
        ForecastDirection::Long => raw,
        ForecastDirection::Short => -raw,
    })
}

struct CrowdEntrySettlementAdapter {
    settlements_csv: PathBuf,
    delivered: HashSet<String>,
}

impl CrowdEntrySettlementAdapter {
    fn open(settlements_csv: impl AsRef<Path>) -> anyhow::Result<Self> {
        let settlements_csv = settlements_csv.as_ref().to_path_buf();
        prepare_csv_header(
            &settlements_csv,
            SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_settlement_ids(&settlements_csv)?;
        Ok(Self {
            settlements_csv,
            delivered,
        })
    }
}

impl SettlementAdapter for CrowdEntrySettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == PAYLOAD_VERSION,
            "unsupported crowd-entry settlement payload version {}",
            task.payload_version
        );
        let payload: CrowdEntrySettlementPayload =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid crowd-entry settlement payload")?;
        Ok(serde_json::to_value(resolve_crowd_entry_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntrySettlementResult = serde_json::from_value(result.result_json.clone())
            .context("invalid crowd-entry settlement result")?;
        let already_present = self.delivered.contains(&row.settlement_id);
        if !already_present {
            append_csv_row(
                &self.settlements_csv,
                SETTLEMENT_CSV_HEADER,
                &settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivered.insert(row.settlement_id.clone());
        }
        Ok(DeliveryReceipt {
            already_present,
            notification: None,
        })
    }
}

pub struct CrowdEntrySettlementRuntime {
    kernel: SettlementKernel,
    dispatcher: SettlementDispatcher,
}

impl std::fmt::Debug for CrowdEntrySettlementRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CrowdEntrySettlementRuntime")
    }
}

impl CrowdEntrySettlementRuntime {
    pub fn open(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let database_path = database_path.as_ref();
        ensure!(
            normalize_path(database_path)?
                != normalize_path(Path::new(&config.settlement.database_path))?,
            "crowd-entry settlement database overlaps configured settlement database"
        );
        let adapter = CrowdEntrySettlementAdapter::open(settlements_csv)?;
        let kernel = SettlementKernel::new(SqliteSettlementStore::open(
            database_path,
            config.settlement.busy_timeout_ms,
        )?);
        let mut registry = AdapterRegistry::new();
        registry.register(Box::new(adapter))?;
        let dispatcher = SettlementDispatcher::new(
            SqliteSettlementStore::open(database_path, config.settlement.busy_timeout_ms)?,
            registry,
            config.settlement.delivery_retry_base_ms,
            config.settlement.delivery_retry_max_ms,
        );
        Ok(Self { kernel, dispatcher })
    }

    pub fn register(
        &mut self,
        registered: &RegisteredForecast,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&task_draft(registered, max_lag_ms)?, now_ms)
    }

    pub fn observe_trades(
        &mut self,
        trades: impl IntoIterator<Item = SettlementTrade>,
    ) -> anyhow::Result<Vec<SettlementEvidence>> {
        self.kernel.observe_trades(trades)
    }

    pub fn dispatch_due(&mut self, now_ms: i64) -> anyhow::Result<SettlementDispatchReport> {
        self.dispatcher.dispatch_due_report(now_ms)
    }
}

fn settlement_fields(row: &CrowdEntrySettlementResult) -> Vec<String> {
    vec![
        row.schema_version.clone(),
        row.result_version.clone(),
        row.settlement_id.clone(),
        row.forecast_id.clone(),
        row.direction.as_str().to_owned(),
        row.signal_ts_ms.to_string(),
        row.window_start_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        row.outcome.clone(),
        row.entry_price.to_string(),
        row.settlement_price.to_string(),
        row.intent_observation_protocol.clone(),
        row.observed_aggressive_direction
            .map(ForecastDirection::as_str)
            .unwrap_or_default()
            .to_owned(),
        row.intent_prediction_correct
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.event_direction.clone().unwrap_or_default(),
        optional_f64(row.follow_result_r),
        optional_f64(row.fade_result_r),
        optional_f64(row.mfe_bps),
        optional_f64(row.mae_bps),
        row.price_protocol.clone(),
    ]
}

fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn load_settlement_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = crate::storage::csv::parse_line(&header);
    let Some(id_index) = headers.iter().position(|field| field == "settlement_id") else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = crate::storage::csv::parse_line(&line?);
        if let Some(id) = fields.get(id_index).filter(|id| !id.is_empty()) {
            ids.insert(id.clone());
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use chrono::Utc;

    use crate::{
        config::Config,
        crowd_entry::{
            forecast::{
                ForecastDirection, ForecastDraft, ForecastId, ForecastState, IntentScores,
                RegisteredForecast, ZoneBand, ZoneId, ZoneSource,
            },
            settlement::{
                ADAPTER_VERSION, CrowdEntrySettlementResult, CrowdEntrySettlementRuntime,
                INTENT_OBSERVATION_PROTOCOL, PAYLOAD_VERSION, RESULT_VERSION,
                resolve_crowd_entry_payload, task_draft,
            },
        },
        event_contract::SETTLEMENT_PRICE_PROTOCOL,
        settlement::{SettlementEvidence, SettlementId, SettlementTrade},
    };

    fn temp_path(name: &str, extension: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-settlement-{name}-{}-{}.{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default(),
            extension
        ))
    }

    fn registered(key: &str, direction: ForecastDirection) -> RegisteredForecast {
        let signal_ts_ms = 1_600_000;
        let window_start_ms = 1_200_000;
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(window_start_ms, zone, ZoneSource::Round).unwrap();
        let mut forecast_id = ForecastId::new(&zone_id, direction);
        if key != "default" {
            let alternate_zone = ZoneId::new(
                window_start_ms,
                ZoneBand::normalized(101_000.0, 5.0).unwrap(),
                ZoneSource::Round,
            )
            .unwrap();
            forecast_id = ForecastId::new(&alternate_zone, direction);
        }
        let draft = ForecastDraft {
            forecast_id,
            zone_id,
            zone,
            sources: vec![ZoneSource::Round],
            direction,
            scores: IntentScores {
                long: if direction == ForecastDirection::Long {
                    82
                } else {
                    20
                },
                short: if direction == ForecastDirection::Short {
                    82
                } else {
                    20
                },
            },
            signal_ts_ms,
            window_start_ms,
            target_ts_ms: 1_800_000,
            entry_price: 100_000.0,
        };
        RegisteredForecast {
            best_price: draft.entry_price,
            worst_price: draft.entry_price,
            draft,
            state: ForecastState::Registered,
        }
    }

    #[test]
    fn mid_window_forecast_targets_current_wall_clock_boundary() {
        let task = task_draft(&registered("default", ForecastDirection::Long), 5_000).unwrap();

        assert_eq!(task.target_ts_ms, 1_800_000);
        assert_ne!(task.target_ts_ms, 2_200_000);
        assert_eq!(task.price_protocol, SETTLEMENT_PRICE_PROTOCOL);
        assert_eq!(task.adapter_version, ADAPTER_VERSION);
        assert_eq!(task.payload_version, PAYLOAD_VERSION);
    }

    #[test]
    fn intent_correctness_is_separate_from_follow_and_fade_event_results() {
        let task = task_draft(&registered("default", ForecastDirection::Long), 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json).unwrap();
        let evidence = SettlementEvidence {
            settlement_id: task.settlement_id,
            aggregate_trade_id: 7,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 1_800_000,
            actual_ts_ms: 1_800_001,
            price: 100_100.0,
            lag_ms: 1,
            timely: true,
            aggressive_buy: Some(false),
            high_price: Some(100_150.0),
            high_ts_ms: Some(1_700_000),
            low_price: Some(99_950.0),
            low_ts_ms: Some(1_650_000),
        };

        let result = resolve_crowd_entry_payload(&payload, &evidence).unwrap();

        assert_eq!(result.intent_prediction_correct, Some(false));
        assert_eq!(
            result.intent_observation_protocol,
            INTENT_OBSERVATION_PROTOCOL
        );
        assert_eq!(result.follow_result_r, Some(0.8));
        assert_eq!(result.fade_result_r, Some(-1.0));
    }

    #[test]
    fn late_evidence_is_invalid_without_win_or_r_values() {
        let task = task_draft(&registered("default", ForecastDirection::Short), 5_000).unwrap();
        let payload = serde_json::from_value(task.payload_json).unwrap();
        let evidence = SettlementEvidence {
            settlement_id: task.settlement_id,
            aggregate_trade_id: 8,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 1_800_000,
            actual_ts_ms: 1_805_001,
            price: 99_900.0,
            lag_ms: 5_001,
            timely: false,
            aggressive_buy: Some(false),
            high_price: Some(100_020.0),
            high_ts_ms: Some(1_700_000),
            low_price: Some(99_850.0),
            low_ts_ms: Some(1_750_000),
        };

        let result = resolve_crowd_entry_payload(&payload, &evidence).unwrap();

        assert_eq!(result.outcome, "INVALID_LATE");
        assert_eq!(result.intent_prediction_correct, None);
        assert_eq!(result.follow_result_r, None);
        assert_eq!(result.fade_result_r, None);
    }

    #[test]
    fn timely_kernel_evidence_delivers_one_independent_csv_row() {
        let database = temp_path("timely", "sqlite3");
        let csv = temp_path("timely", "csv");
        let config = Config::default();
        let mut runtime = CrowdEntrySettlementRuntime::open(&database, &csv, &config).unwrap();
        let registration = registered("default", ForecastDirection::Long);

        runtime.register(&registration, 1_600_000, 5_000).unwrap();
        runtime
            .observe_trades([SettlementTrade {
                aggregate_trade_id: 9,
                event_ts_ms: 1_800_001,
                price: 100_100.0,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            }])
            .unwrap();
        let report = runtime.dispatch_due(1_800_002).unwrap();

        assert_eq!(report.acknowledged_results.len(), 1);
        let result: CrowdEntrySettlementResult =
            serde_json::from_value(report.acknowledged_results[0].result_json.clone()).unwrap();
        assert_eq!(result.result_version, RESULT_VERSION);
        assert!(result.timely);
        assert_eq!(fs::read_to_string(&csv).unwrap().lines().count(), 2);
        drop(runtime);
        let _ = fs::remove_file(database);
        let _ = fs::remove_file(csv);
    }

    #[test]
    fn runtime_rejects_existing_configured_settlement_database() {
        let config = Config::default();
        let csv = temp_path("overlap", "csv");

        let error = CrowdEntrySettlementRuntime::open(
            PathBuf::from(&config.settlement.database_path),
            csv,
            &config,
        )
        .expect_err("crowd-entry runtime must not share the configured database");

        assert!(error.to_string().contains("configured settlement database"));
    }

    #[test]
    fn settlement_id_uses_only_the_crowd_entry_lane() {
        let task = task_draft(&registered("default", ForecastDirection::Long), 5_000).unwrap();
        assert_eq!(
            task.settlement_id,
            SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                registered("default", ForecastDirection::Long)
                    .draft
                    .forecast_id
                    .as_str()
            )
            .unwrap()
        );
    }
}
