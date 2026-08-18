use super::*;

struct CrowdEntrySettlementAdapter {
    settlements_csv: PathBuf,
    delivered: HashSet<String>,
    advice_settlements_csv: PathBuf,
    advice_delivered: HashSet<String>,
}

impl CrowdEntrySettlementAdapter {
    fn open(
        settlements_csv: impl AsRef<Path>,
        advice_settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let settlements_csv = settlements_csv.as_ref().to_path_buf();
        let advice_settlements_csv = advice_settlements_csv.as_ref().to_path_buf();
        initialize_csv(
            &settlements_csv,
            SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_settlement_ids(&settlements_csv)?;
        initialize_csv(
            &advice_settlements_csv,
            ADVICE_SETTLEMENT_CSV_HEADER,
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
            matches!(
                task.payload_version.as_str(),
                PAYLOAD_VERSION | LEGACY_PAYLOAD_VERSION
            ),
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
        let base_already_present = self.delivered.contains(&row.settlement_id);
        let advice_already_present =
            row.advice.is_none() || self.advice_delivered.contains(&row.settlement_id);
        if !base_already_present {
            append_csv_row(
                &self.settlements_csv,
                SETTLEMENT_CSV_HEADER,
                &settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivered.insert(row.settlement_id.clone());
        }
        if row.advice.is_some() && !advice_already_present {
            append_csv_row(
                &self.advice_settlements_csv,
                ADVICE_SETTLEMENT_CSV_HEADER,
                &advice_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.advice_delivered.insert(row.settlement_id.clone());
        }
        Ok(DeliveryReceipt {
            already_present: base_already_present && advice_already_present,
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
        advice_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let database_path = database_path.as_ref();
        ensure!(
            normalize_path(database_path)?
                != normalize_path(Path::new(&config.settlement.database_path))?,
            "crowd-entry settlement database overlaps configured settlement database"
        );
        let adapter = CrowdEntrySettlementAdapter::open(settlements_csv, advice_settlements_csv)?;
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
        advice: Option<&StructuralAdviceV1>,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&task_draft(registered, advice, max_lag_ms)?, now_ms)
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
