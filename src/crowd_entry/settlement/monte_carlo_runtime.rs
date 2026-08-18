use super::*;

struct CrowdEntryMonteCarloSettlementAdapter {
    settlements_csv: PathBuf,
    delivered: HashSet<String>,
    crowd_path_settlements_csv: PathBuf,
    crowd_path_delivered: HashSet<String>,
}

struct CrowdEntryJointPathSettlementAdapter {
    recorder: JointPathRecorder,
}

struct CrowdEntryDualShadowSettlementAdapter {
    recorder: DualShadowRecorder,
}

impl CrowdEntryJointPathSettlementAdapter {
    fn open(
        estimates_csv: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            recorder: JointPathRecorder::open(estimates_csv, settlements_csv)?,
        })
    }
}

impl SettlementAdapter for CrowdEntryJointPathSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        JOINT_PATH_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        JOINT_PATH_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == JOINT_PATH_PAYLOAD_VERSION,
            "unsupported Crowd Entry joint-path payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryJointPathSettlementPayloadV1 =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid Crowd Entry joint-path settlement payload")?;
        Ok(serde_json::to_value(
            resolve_crowd_entry_joint_path_payload(&payload, evidence)?,
        )?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntryJointPathSettlementResultV1 =
            serde_json::from_value(result.result_json.clone())
                .context("invalid Crowd Entry joint-path settlement result")?;
        let appended = self.recorder.append_settlement(&row)?;
        Ok(DeliveryReceipt {
            already_present: !appended,
            notification: None,
        })
    }
}

impl CrowdEntryDualShadowSettlementAdapter {
    fn open(layout: &CrowdEntryOutputLayout) -> anyhow::Result<Self> {
        Ok(Self {
            recorder: DualShadowRecorder::open(layout)?,
        })
    }
}

impl SettlementAdapter for CrowdEntryDualShadowSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        DUAL_SHADOW_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        DUAL_SHADOW_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == DUAL_SHADOW_PAYLOAD_VERSION,
            "unsupported Crowd Entry dual-shadow payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryDualShadowSettlementPayloadV1 =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid Crowd Entry dual-shadow settlement payload")?;
        Ok(serde_json::to_value(
            resolve_crowd_entry_dual_shadow_payload(&payload, evidence)?,
        )?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let result: CrowdEntryDualShadowSettlementResultV1 =
            serde_json::from_value(result.result_json.clone())
                .context("invalid Crowd Entry dual-shadow settlement result")?;
        ensure!(
            result.schema_version == DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION
                && result.result_version == DUAL_SHADOW_RESULT_VERSION,
            "unsupported Crowd Entry dual-shadow settlement result"
        );
        let appended = self.recorder.append_settlement(&result.record)?;
        Ok(DeliveryReceipt {
            already_present: !appended,
            notification: None,
        })
    }
}

impl CrowdEntryMonteCarloSettlementAdapter {
    fn open(
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let settlements_csv = settlements_csv.as_ref().to_path_buf();
        let crowd_path_settlements_csv = crowd_path_settlements_csv.as_ref().to_path_buf();
        initialize_csv(
            &settlements_csv,
            MONTE_CARLO_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let delivered = load_settlement_ids(&settlements_csv)?;
        initialize_csv(
            &crowd_path_settlements_csv,
            CROWD_PATH_SETTLEMENT_CSV_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let crowd_path_delivered = load_settlement_ids(&crowd_path_settlements_csv)?;
        Ok(Self {
            settlements_csv,
            delivered,
            crowd_path_settlements_csv,
            crowd_path_delivered,
        })
    }
}

impl SettlementAdapter for CrowdEntryMonteCarloSettlementAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::CrowdEntryForecast
    }

    fn adapter_version(&self) -> &'static str {
        MONTE_CARLO_ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        MONTE_CARLO_RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        ensure!(
            task.payload_version == MONTE_CARLO_PAYLOAD_VERSION
                || task.payload_version == LEGACY_MONTE_CARLO_PAYLOAD_VERSION,
            "unsupported Crowd Entry Monte Carlo payload version {}",
            task.payload_version
        );
        let payload: CrowdEntryMonteCarloSettlementPayload =
            serde_json::from_value(task.payload_json.clone())
                .context("invalid Crowd Entry Monte Carlo settlement payload")?;
        Ok(serde_json::to_value(
            resolve_crowd_entry_monte_carlo_payload(&payload, evidence)?,
        )?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let row: CrowdEntryMonteCarloSettlementResult =
            serde_json::from_value(result.result_json.clone())
                .context("invalid Crowd Entry Monte Carlo settlement result")?;
        let already_present = self.delivered.contains(&row.settlement_id);
        if !already_present {
            append_csv_row(
                &self.settlements_csv,
                MONTE_CARLO_SETTLEMENT_CSV_HEADER,
                &monte_carlo_settlement_fields(&row),
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.delivered.insert(row.settlement_id.clone());
        }
        let path_expected =
            row.monte_carlo.crowd_path.is_some() && row.crowd_path_observation.is_some();
        let path_already_present =
            !path_expected || self.crowd_path_delivered.contains(&row.settlement_id);
        if path_expected && !path_already_present {
            append_csv_row(
                &self.crowd_path_settlements_csv,
                CROWD_PATH_SETTLEMENT_CSV_HEADER,
                &crowd_path_settlement_fields(&row)?,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            )?;
            self.crowd_path_delivered.insert(row.settlement_id.clone());
        }
        Ok(DeliveryReceipt {
            already_present: already_present && path_already_present,
            notification: None,
        })
    }
}

pub struct CrowdEntryMonteCarloSettlementRuntime {
    kernel: SettlementKernel,
    dispatcher: SettlementDispatcher,
}

impl std::fmt::Debug for CrowdEntryMonteCarloSettlementRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CrowdEntryMonteCarloSettlementRuntime")
    }
}

impl CrowdEntryMonteCarloSettlementRuntime {
    pub fn open(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            None,
            None,
            config,
        )
    }

    pub fn open_with_joint_path(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        joint_path_estimates_csv: impl AsRef<Path>,
        joint_path_settlements_csv: impl AsRef<Path>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            Some((
                joint_path_estimates_csv.as_ref().to_path_buf(),
                joint_path_settlements_csv.as_ref().to_path_buf(),
            )),
            None,
            config,
        )
    }

    pub fn open_with_dual_shadow(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        dual_shadow_layout: &CrowdEntryOutputLayout,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            None,
            Some(dual_shadow_layout.clone()),
            config,
        )
    }

    pub fn open_with_joint_path_and_dual_shadow(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        joint_path_estimates_csv: impl AsRef<Path>,
        joint_path_settlements_csv: impl AsRef<Path>,
        dual_shadow_layout: &CrowdEntryOutputLayout,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Self::open_internal(
            database_path,
            settlements_csv,
            crowd_path_settlements_csv,
            Some((
                joint_path_estimates_csv.as_ref().to_path_buf(),
                joint_path_settlements_csv.as_ref().to_path_buf(),
            )),
            Some(dual_shadow_layout.clone()),
            config,
        )
    }

    fn open_internal(
        database_path: impl AsRef<Path>,
        settlements_csv: impl AsRef<Path>,
        crowd_path_settlements_csv: impl AsRef<Path>,
        joint_path_paths: Option<(PathBuf, PathBuf)>,
        dual_shadow_layout: Option<CrowdEntryOutputLayout>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let database_path = database_path.as_ref();
        ensure!(
            normalize_path(database_path)?
                != normalize_path(Path::new(&config.settlement.database_path))?,
            "Crowd Entry Monte Carlo database overlaps configured settlement database"
        );
        let adapter = CrowdEntryMonteCarloSettlementAdapter::open(
            settlements_csv,
            crowd_path_settlements_csv,
        )?;
        let kernel = SettlementKernel::new(SqliteSettlementStore::open(
            database_path,
            config.settlement.busy_timeout_ms,
        )?);
        let mut registry = AdapterRegistry::new();
        registry.register(Box::new(adapter))?;
        if let Some((estimates_csv, settlements_csv)) = joint_path_paths {
            registry.register(Box::new(CrowdEntryJointPathSettlementAdapter::open(
                estimates_csv,
                settlements_csv,
            )?))?;
        }
        if let Some(layout) = dual_shadow_layout.as_ref() {
            registry.register(Box::new(CrowdEntryDualShadowSettlementAdapter::open(
                layout,
            )?))?;
        }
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
            .register(&monte_carlo_task_draft(registered, max_lag_ms)?, now_ms)
    }

    pub fn register_with_probability(
        &mut self,
        registered: &RegisteredContract,
        final_probability: &FinalProbabilityEstimateV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel.register(
            &monte_carlo_task_draft_with_probability(
                registered,
                Some(final_probability),
                max_lag_ms,
            )?,
            now_ms,
        )
    }

    pub fn register_joint_path(
        &mut self,
        signal: &JointPathFrozenSignalV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel
            .register(&joint_path_task_draft(signal, max_lag_ms)?, now_ms)
    }

    pub fn register_dual_shadow_first_ready(
        &mut self,
        freeze: &ShadowProbabilityFreezeV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel.register(
            &dual_shadow_first_ready_task_draft(freeze, max_lag_ms)?,
            now_ms,
        )
    }

    pub fn register_dual_shadow_comparison(
        &mut self,
        comparison: &ShadowComparisonFreezeV1,
        now_ms: i64,
        max_lag_ms: i64,
    ) -> anyhow::Result<Registration> {
        self.kernel.register(
            &dual_shadow_comparison_task_draft(comparison, max_lag_ms)?,
            now_ms,
        )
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

    pub fn pending_payloads(&self) -> anyhow::Result<Vec<CrowdEntryMonteCarloSettlementPayload>> {
        self.kernel
            .store()
            .nonterminal_tasks()?
            .into_iter()
            .filter(|task| {
                task.payload_version == MONTE_CARLO_PAYLOAD_VERSION
                    || task.payload_version == LEGACY_MONTE_CARLO_PAYLOAD_VERSION
            })
            .map(|task| {
                ensure!(
                    task.lane == SettlementLane::CrowdEntryForecast,
                    "pending Monte Carlo task is outside the Crowd Entry lane"
                );
                ensure!(
                    task.adapter_version == MONTE_CARLO_ADAPTER_VERSION,
                    "pending Monte Carlo task adapter changed"
                );
                let payload: CrowdEntryMonteCarloSettlementPayload =
                    serde_json::from_value(task.payload_json.clone())
                        .context("invalid pending Crowd Entry Monte Carlo payload")?;
                let expected_id =
                    SettlementId::new(SettlementLane::CrowdEntryForecast, &payload.contract_id)?;
                ensure!(
                    task.settlement_id == expected_id,
                    "pending Crowd Entry Monte Carlo settlement identity changed"
                );
                ensure!(
                    task.target_ts_ms == payload.target_ts_ms,
                    "pending Crowd Entry Monte Carlo target changed"
                );
                validate_signal_relative_payload(&payload)?;
                Ok(payload)
            })
            .collect()
    }

    pub fn pending_joint_path_signals(&self) -> anyhow::Result<Vec<JointPathFrozenSignalV1>> {
        self.kernel
            .store()
            .nonterminal_tasks()?
            .into_iter()
            .filter(|task| task.payload_version == JOINT_PATH_PAYLOAD_VERSION)
            .map(|task| {
                ensure!(
                    task.lane == SettlementLane::CrowdEntryForecast
                        && task.adapter_version == JOINT_PATH_ADAPTER_VERSION,
                    "pending joint-path task identity changed"
                );
                let payload: CrowdEntryJointPathSettlementPayloadV1 =
                    serde_json::from_value(task.payload_json)
                        .context("invalid pending Crowd Entry joint-path payload")?;
                ensure!(
                    task.target_ts_ms == payload.signal.target_ts_ms,
                    "pending Crowd Entry joint-path target changed"
                );
                Ok(payload.signal)
            })
            .collect()
    }

    pub fn acknowledged_result(
        &self,
        contract_id: &ContractId,
    ) -> anyhow::Result<Option<StoredSettlementResult>> {
        let settlement_id =
            SettlementId::new(SettlementLane::CrowdEntryForecast, contract_id.as_str())?;
        Ok(self
            .dispatcher
            .store()
            .result(&settlement_id)?
            .filter(|result| result.acknowledged_at_ms.is_some()))
    }

    pub fn acknowledged_joint_path_result(
        &self,
        signal_id: &str,
    ) -> anyhow::Result<Option<StoredSettlementResult>> {
        let settlement_id = SettlementId::new(SettlementLane::CrowdEntryForecast, signal_id)?;
        Ok(self
            .dispatcher
            .store()
            .result(&settlement_id)?
            .filter(|result| {
                result.acknowledged_at_ms.is_some()
                    && result.result_version == JOINT_PATH_RESULT_VERSION
            }))
    }
}

fn monte_carlo_settlement_fields(row: &CrowdEntryMonteCarloSettlementResult) -> Vec<String> {
    vec![
        row.schema_version.clone(),
        row.result_version.clone(),
        row.settlement_id.clone(),
        row.contract_id.clone(),
        row.forecast_id.clone(),
        row.signal_ts_ms.to_string(),
        row.window_start_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        row.window_open_price.to_string(),
        row.signal_price.to_string(),
        row.settlement_price.to_string(),
        row.event_direction.clone().unwrap_or_default(),
        row.monte_carlo.version.clone(),
        row.monte_carlo.seed.to_string(),
        row.monte_carlo.path_count.to_string(),
        optional_f64(row.monte_carlo.p_up),
        optional_f64(row.monte_carlo.p_down),
        optional_f64(row.monte_carlo.p_up_ci_low),
        optional_f64(row.monte_carlo.p_up_ci_high),
        optional_f64(row.up_probability_squared_error),
        serde_json::to_string(&row.monte_carlo.parameter_snapshot)
            .expect("Monte Carlo parameter snapshot is serializable"),
        row.price_protocol.clone(),
    ]
}

fn crowd_path_settlement_fields(
    row: &CrowdEntryMonteCarloSettlementResult,
) -> anyhow::Result<Vec<String>> {
    let path = row
        .monte_carlo
        .crowd_path
        .as_ref()
        .context("crowd path settlement is missing frozen probabilities")?;
    let observed = row
        .crowd_path_observation
        .as_ref()
        .context("crowd path settlement is missing observed path")?;
    let mut fields = vec![
        CROWD_PATH_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        row.result_version.clone(),
        row.settlement_id.clone(),
        row.contract_id.clone(),
        row.forecast_id.clone(),
        row.signal_ts_ms.to_string(),
        row.window_start_ms.to_string(),
        row.target_ts_ms.to_string(),
        row.actual_ts_ms.to_string(),
        row.lag_ms.to_string(),
        row.timely.to_string(),
        path.version.clone(),
        path.primary_direction.as_str().to_owned(),
        path.entry_zone.lower.to_string(),
        path.entry_zone.upper.to_string(),
        path.adverse_liquidity_zone.lower.to_string(),
        path.adverse_liquidity_zone.upper.to_string(),
        path.p_entry_zone_touch.to_string(),
        path.p_primary_activation.to_string(),
        optional_f64(path.p_follow_given_activation),
        optional_f64(path.p_absorb_reverse_given_activation),
        optional_f64(path.p_sweep_reverse_given_activation),
        optional_f64(path.p_direct_opposite_given_activation),
        optional_f64(path.p_reclaim_given_sweep),
    ];
    if let Some(joint) = &path.joint_v2 {
        fields.extend([
            joint.p_follow.to_string(),
            joint.p_opposite.to_string(),
            joint.p_flat.to_string(),
            joint.p_unresolved.to_string(),
            joint.p_direct.to_string(),
            joint.p_absorption.to_string(),
            joint.p_sweep_reclaim.to_string(),
            joint.p_sweep_no_reclaim.to_string(),
            joint.p_none.to_string(),
            joint.p_follow_direct.to_string(),
            joint.p_follow_absorption.to_string(),
            joint.p_follow_sweep_reclaim.to_string(),
            joint.p_follow_sweep_no_reclaim.to_string(),
            joint.p_opposite_direct.to_string(),
            joint.p_opposite_absorption.to_string(),
            joint.p_opposite_sweep_reclaim.to_string(),
            joint.p_opposite_sweep_no_reclaim.to_string(),
            joint.p_flat_none.to_string(),
            joint.p_unresolved_none.to_string(),
            optional_f64(joint.p_follow_given_decisive_activation),
            optional_f64(joint.p_opposite_given_decisive_activation),
            optional_f64(joint.p_follow_direct_given_follow),
            optional_f64(joint.p_follow_absorption_given_follow),
            optional_f64(joint.p_follow_sweep_reclaim_given_follow),
            optional_f64(joint.p_follow_sweep_no_reclaim_given_follow),
            optional_f64(joint.p_opposite_direct_given_opposite),
            optional_f64(joint.p_opposite_absorption_given_opposite),
            optional_f64(joint.p_opposite_sweep_reclaim_given_opposite),
            optional_f64(joint.p_opposite_sweep_no_reclaim_given_opposite),
        ]);
    } else {
        fields.extend(std::iter::repeat_n(String::new(), 29));
    }
    fields.extend([
        observed.entry_zone_touched.to_string(),
        observed.adverse_zone_touched.to_string(),
        observed.reclaimed_by_settlement.to_string(),
        observed.terminal_relation.clone(),
        observed
            .settlement_relation
            .map(settlement_relation_label)
            .unwrap_or_default()
            .to_owned(),
        observed
            .path_mechanism
            .map(path_mechanism_label)
            .unwrap_or_default()
            .to_owned(),
        row.event_direction.clone().unwrap_or_default(),
        row.window_open_price.to_string(),
        row.settlement_price.to_string(),
        row.price_protocol.clone(),
    ]);
    Ok(fields)
}

const fn settlement_relation_label(relation: SettlementRelation) -> &'static str {
    match relation {
        SettlementRelation::Follow => "FOLLOW",
        SettlementRelation::Opposite => "OPPOSITE",
        SettlementRelation::Flat => "FLAT",
        SettlementRelation::Unresolved => "UNRESOLVED",
    }
}

const fn path_mechanism_label(mechanism: PathMechanism) -> &'static str {
    match mechanism {
        PathMechanism::Direct => "DIRECT",
        PathMechanism::LiquiditySweepReclaim => "LIQUIDITY_SWEEP_RECLAIM",
        PathMechanism::LiquiditySweepNoReclaim => "LIQUIDITY_SWEEP_NO_RECLAIM",
        PathMechanism::Absorption => "ABSORPTION",
        PathMechanism::None => "NONE",
    }
}
