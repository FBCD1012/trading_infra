use super::*;

struct CrowdEntryContractSettlementAdapter {
    settlements_csv: PathBuf,
    delivered: HashSet<String>,
    advice_settlements_csv: PathBuf,
    advice_delivered: HashSet<String>,
}

impl CrowdEntryContractSettlementAdapter {
    fn open(
        settlements_csv: impl AsRef<Path>,
        advice_settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let settlements_csv = settlements_csv.as_ref().to_path_buf();
        let advice_settlements_csv = advice_settlements_csv.as_ref().to_path_buf();
        initialize_csv(
            &settlements_csv,
            CONTRACT_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_settlement_ids(&settlements_csv)?;
        initialize_csv(
            &advice_settlements_csv,
            CONTRACT_ADVICE_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let advice_delivered = load_settlement_ids(&advice_settlements_csv)?;
        Ok(Self {
            settlements_csv,
            delivered,
            advice_settlements_csv,
            advice_delivered,
        })
    }
}

impl SettlementAdapter for CrowdEntryContractSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        CONTRACT_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        CONTRACT_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == CONTRACT_PAYLOAD_VERSION,
            "unsupported crowd-entry contract payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryContractSettlementPayload =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid crowd-entry contract settlement payload")?;
        Ok(serde_json::to_value(resolve_crowd_entry_contract_payload(
            &payload, evidence,
        )?)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntryContractSettlementResult =
            serde_json::from_value(result.result_json.clone())
                .context("invalid crowd-entry contract settlement result")?;
        let settlement_id = &row.base.settlement_id;
        let base_already_present = self.delivered.contains(settlement_id);
        let advice_already_present = self.advice_delivered.contains(settlement_id);
        if !base_already_present {
            append_csv_row(
                &self.settlements_csv,
                CONTRACT_SETTLEMENT_CSV_HEADER,
                &contract_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivered.insert(settlement_id.clone());
        }
        if !advice_already_present {
            append_csv_row(
                &self.advice_settlements_csv,
                CONTRACT_ADVICE_SETTLEMENT_CSV_HEADER,
                &contract_advice_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.advice_delivered.insert(settlement_id.clone());
        }
        Ok(DeliveryReceipt {
            already_present: base_already_present && advice_already_present,
            notification: None,
        })
    }
}

pub struct CrowdEntryContractSettlementRuntime {
    kernel: SettlementKernel,
    dispatcher: SettlementDispatcher,
}

impl std::fmt::Debug for CrowdEntryContractSettlementRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CrowdEntryContractSettlementRuntime")
    }
}

impl CrowdEntryContractSettlementRuntime {
    pub fn open(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        advice_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let database_path = database_path.as_ref();
        ensure!(
            normalize_path(database_path)?
                != normalize_path(Path::new(&config.settlement.database_path))?,
            "crowd-entry contract settlement database overlaps configured settlement database"
        );
        let adapter =
            CrowdEntryContractSettlementAdapter::open(settlements_csv, advice_settlements_csv)?;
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
        registered: &RegisteredContract,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&contract_task_draft(registered, max_lag_ms)?, now_ms)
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

pub(super) fn settlement_fields(row: &CrowdEntrySettlementResult) -> Vec<String> {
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

fn contract_settlement_fields(row: &CrowdEntryContractSettlementResult) -> Vec<String> {
    let mut base = settlement_fields(&row.base);
    let remaining = base.split_off(3);
    base.extend([
        row.contract_id.clone(),
        row.base.forecast_id.clone(),
        row.primary_zone_id.clone(),
        row.resonance_zone_ids.join("|"),
        row.initial_conflict_zone_ids.join("|"),
    ]);
    base.extend(remaining.into_iter().skip(1));
    base
}

pub(super) fn advice_settlement_fields(row: &CrowdEntrySettlementResult) -> Vec<String> {
    let advice = row
        .advice
        .as_ref()
        .expect("advice settlement fields require frozen advice");
    vec![
        ADVICE_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        advice.advice_version.clone(),
        row.settlement_id.clone(),
        row.forecast_id.clone(),
        row.signal_ts_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        advice.action.as_str().to_owned(),
        advice
            .recommended_direction
            .map(EventContractDirection::as_str)
            .unwrap_or_default()
            .to_owned(),
        advice.structural_up_probability.to_string(),
        advice.structural_down_probability.to_string(),
        advice.calibrated.to_string(),
        row.event_direction.clone().unwrap_or_default(),
        row.advice_correct
            .map(|value| value.to_string())
            .unwrap_or_default(),
        optional_f64(row.up_probability_squared_error),
        row.entry_price.to_string(),
        row.settlement_price.to_string(),
        row.price_protocol.clone(),
    ]
}

fn contract_advice_settlement_fields(row: &CrowdEntryContractSettlementResult) -> Vec<String> {
    let mut base = advice_settlement_fields(&row.base);
    let remaining = base.split_off(3);
    base.extend([
        row.contract_id.clone(),
        row.base.forecast_id.clone(),
        row.primary_zone_id.clone(),
        row.resonance_zone_ids.join("|"),
        row.initial_conflict_zone_ids.join("|"),
    ]);
    base.extend(remaining.into_iter().skip(1));
    base[0] = CONTRACT_ADVICE_SETTLEMENT_SCHEMA_VERSION.to_owned();
    base
}

pub(super) fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

pub(super) fn load_settlement_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(id_index) = headers.iter().position(|field| field == "settlement_id") else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(id) = fields.get(id_index).filter(|id| !id.is_empty()) {
            ids.insert(id.clone());
        }
    }
    Ok(ids)
}
