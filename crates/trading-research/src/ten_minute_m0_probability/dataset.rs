use super::*;

pub fn persist_m0_model_atomic(
    path: &Path,
    model: &FrozenM0ProbabilityModelV1,
    expected_kind: M0ModelKind,
    expected_protocol_hash: &str,
) -> anyhow::Result<()> {
    validate_m0_model_identity(model, expected_kind, expected_protocol_hash)?;
    trading_infra::storage::atomic_json::write_pretty_durable(path, model)
        .with_context(|| format!("failed to persist M0 model {}", path.display()))
}

fn validate_m0_model_identity(
    model: &FrozenM0ProbabilityModelV1,
    expected_kind: M0ModelKind,
    expected_protocol_hash: &str,
) -> anyhow::Result<()> {
    ensure!(
        !expected_protocol_hash.trim().is_empty(),
        "expected M0 protocol hash must be non-empty"
    );
    validate_m0_model(model)?;
    ensure!(
        model.model_kind == expected_kind,
        "M0 model kind does not match artifact channel"
    );
    ensure!(
        model.protocol_hash == expected_protocol_hash,
        "M0 model protocol mismatch"
    );
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0DatasetSummary {
    pub input_rows: usize,
    pub accepted_events: usize,
    pub rejected_legacy_schema: usize,
    pub rejected_late: usize,
    pub rejected_incomplete: usize,
    pub rejected_inconsistent_contract: usize,
    pub rejected_protocol_mismatch: usize,
    pub rejected_settlement_source: usize,
    pub rejected_non_m0: usize,
    pub rejected_capture_delay: usize,
    pub rejected_duplicate_event: usize,
    pub rejected_missing_context: usize,
    pub rejected_inconsistent_context: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0SettledEvent {
    pub sample_id: String,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub sample_minute: u32,
    pub raw_structural_up_probability: Option<f64>,
    pub up_win: bool,
    pub flat: bool,
    pub up_result_r: f64,
    pub feature_context: TenMinutePricingContextV1,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0Dataset {
    pub events: Vec<M0SettledEvent>,
    pub summary: M0DatasetSummary,
}

pub fn build_m0_dataset(
    loaded: &LoadedTenMinutePricingMarkouts,
    expected_protocol_hash: &str,
    sample_capture_max_delay_ms: i64,
) -> anyhow::Result<M0Dataset> {
    ensure!(
        !expected_protocol_hash.trim().is_empty(),
        "expected M0 source protocol hash must be non-empty"
    );
    ensure!(
        sample_capture_max_delay_ms >= 0 && sample_capture_max_delay_ms < MINUTE_MS,
        "M0 sample capture delay must be within one minute"
    );

    let mut summary = M0DatasetSummary {
        input_rows: loaded.input_rows,
        rejected_legacy_schema: loaded.rejected_legacy_schema,
        rejected_late: loaded.rejected_late,
        rejected_incomplete: loaded.rejected_incomplete,
        rejected_inconsistent_contract: loaded.rejected_inconsistent_contract,
        rejected_protocol_mismatch: loaded.rejected_protocol_mismatch,
        rejected_settlement_source: loaded.rejected_settlement_source,
        ..Default::default()
    };
    let mut records = loaded.accepted.iter().collect::<Vec<_>>();
    records.sort_by(|left, right| {
        left.target_markout_ms
            .cmp(&right.target_markout_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.sample_time_ms.cmp(&right.sample_time_ms))
            .then_with(|| left.sample_id.cmp(&right.sample_id))
    });
    let mut admitted_events = BTreeSet::new();
    let mut events = Vec::new();

    for record in records {
        if record.protocol_hash.as_deref() != Some(expected_protocol_hash) {
            summary.rejected_protocol_mismatch += 1;
            continue;
        }
        let Some(context) = record.context.as_ref() else {
            summary.rejected_missing_context += 1;
            continue;
        };
        let base = &context.base;
        let elapsed_ms = record.sample_time_ms.saturating_sub(base.window_start_ms);
        if elapsed_ms < 0 {
            summary.rejected_inconsistent_context += 1;
            continue;
        }
        let sample_minute = elapsed_ms.div_euclid(MINUTE_MS) as u32;
        if sample_minute != 0 {
            summary.rejected_non_m0 += 1;
            continue;
        }
        if elapsed_ms.rem_euclid(MINUTE_MS) > sample_capture_max_delay_ms {
            summary.rejected_capture_delay += 1;
            continue;
        }
        let context_consistent = context.schema_version == "ten_minute_pricing_context.v1"
            && context.generated_at_ms == record.sample_time_ms
            && base.generated_at_ms == record.sample_time_ms
            && base.target_settlement_ms == record.target_markout_ms
            && record
                .target_markout_ms
                .saturating_sub(base.window_start_ms)
                == TEN_MINUTE_MS;
        if !context_consistent {
            summary.rejected_inconsistent_context += 1;
            continue;
        }
        if !admitted_events.insert(record.event_cluster_id.clone()) {
            summary.rejected_duplicate_event += 1;
            continue;
        }

        let mut feature_context = context.clone();
        feature_context.base.mfe_bps = None;
        feature_context.base.mae_bps = None;
        feature_context.base.strike_cross_count = 0;
        events.push(M0SettledEvent {
            sample_id: record.sample_id.clone(),
            event_cluster_id: record.event_cluster_id.clone(),
            sample_time_ms: record.sample_time_ms,
            target_markout_ms: record.target_markout_ms,
            sample_minute,
            raw_structural_up_probability: record.raw_structural_up_probability,
            up_win: record.up_win,
            flat: record.flat,
            up_result_r: record.up_result_r,
            feature_context,
        });
    }

    summary.accepted_events = events.len();
    Ok(M0Dataset { events, summary })
}
