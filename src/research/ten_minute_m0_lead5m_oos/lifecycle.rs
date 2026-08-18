use super::*;

pub fn update_lead5m_future_oos(
    poly_markouts_path: &Path,
    output_dir: &Path,
) -> anyhow::Result<Lead5mFutureUpdateResultV1> {
    let _lock = AdvisoryFileLock::acquire(
        &output_dir.join(LEAD5M_FUTURE_LOCK_FILE),
        "Lead5m future OOS updater is already locked",
    )?;
    let state_path = output_dir.join(LEAD5M_FUTURE_STATE_FILE);
    let mut state: Lead5mFutureStateV1 =
        serde_json::from_slice(&fs::read(&state_path).with_context(|| {
            format!("failed to read future OOS state {}", state_path.display())
        })?)
        .context("invalid Lead5m future OOS state")?;
    validate_state_identity(&state)?;

    let events_path = output_dir.join(LEAD5M_FUTURE_EVENTS_FILE);
    let mut durable_events = load_future_events(&events_path)?;
    ensure!(
        state
            .consumed_event_ids
            .iter()
            .all(|event_id| durable_events.contains_key(event_id)),
        "Lead5m future OOS state is ahead of the durable event CSV"
    );
    let recovered_events = durable_events
        .keys()
        .filter(|event_id| !state.consumed_event_ids.contains(*event_id))
        .count();

    let loaded = load_poly_two_leg_markouts(poly_markouts_path)?;
    let mut pending_events = BTreeMap::<String, Lead5mFutureEventV1>::new();
    let mut audited_hashes = Vec::new();
    let mut pending_rejections = BTreeMap::<Lead5mFutureRejectionReasonV1, usize>::new();
    for row in &loaded.rows {
        let source_hash = sha256_prefixed(&serde_json::to_vec(row)?);
        if state.audited_source_row_sha256.contains(&source_hash) {
            continue;
        }
        match admit_future_row(row, &state.identity) {
            Ok(event) => {
                let canonical_id = event.canonical_event_id.clone();
                if let Some(existing) = durable_events
                    .get(&canonical_id)
                    .or_else(|| pending_events.get(&canonical_id))
                {
                    ensure!(
                        future_event_hash(existing)? == future_event_hash(&event)?,
                        "conflicting duplicate Lead5m future event {canonical_id}"
                    );
                    *pending_rejections
                        .entry(Lead5mFutureRejectionReasonV1::Duplicate)
                        .or_default() += 1;
                } else {
                    pending_events.insert(canonical_id, event);
                }
            }
            Err(reason) => {
                *pending_rejections.entry(reason).or_default() += 1;
            }
        }
        audited_hashes.push(source_hash);
    }

    for event in pending_events.values() {
        append_future_event(&events_path, event)?;
        durable_events.insert(event.canonical_event_id.clone(), event.clone());
    }
    state.consumed_event_ids = durable_events.keys().cloned().collect();
    state.audited_source_row_sha256.extend(audited_hashes);
    for (reason, count) in pending_rejections {
        *state.rejection_counts.entry(reason).or_default() += count;
    }
    state.generation = state.generation.saturating_add(1);
    let report_events = durable_events.values().cloned().collect::<Vec<_>>();
    let report = build_lead5m_future_report_with_audit(
        &state.identity,
        &report_events,
        loaded.rejected_rows,
        loaded.rejection_counts,
        state.rejection_counts.clone(),
    );
    trading_infra::storage::atomic_json::write_pretty_durable(
        &output_dir.join(LEAD5M_FUTURE_REPORT_FILE),
        &report,
    )?;
    trading_infra::storage::atomic_json::write_pretty_durable(&state_path, &state)?;
    Ok(Lead5mFutureUpdateResultV1 {
        new_events: pending_events.len(),
        recovered_events,
        total_events: durable_events.len(),
        state,
        report,
    })
}

pub fn initialize_lead5m_future_oos(
    reference_dataset_dir: &Path,
    poly_markouts_path: &Path,
    output_dir: &Path,
    frozen_at_ms: i64,
    max_spread: f64,
    requirements: &Lead5mFutureRequirementsV1,
) -> anyhow::Result<Lead5mFutureStateV1> {
    requirements.validate()?;
    ensure!(
        max_spread.is_finite() && (0.0..=1.0).contains(&max_spread),
        "invalid maximum spread"
    );
    let reference = load_verified_lead5m_dataset(reference_dataset_dir)?;
    ensure!(
        frozen_at_ms >= reference.manifest.poly_source_cutoff_ms,
        "freeze clock precedes the reference cutoff"
    );
    let manifest_bytes = fs::read(reference_dataset_dir.join("manifest.json"))
        .context("failed to read reference Lead5m manifest")?;
    let loaded_poly = load_poly_two_leg_markouts(poly_markouts_path)?;
    verify_reference_poly_source_prefixes(
        &reference.manifest.poly_source_sha256,
        &loaded_poly.source_files,
    )?;

    let training_rows = reference
        .rows
        .iter()
        .filter(|row| row.cohort == Lead5mCohortV1::Training)
        .collect::<Vec<_>>();
    ensure!(
        training_rows.len() >= 3,
        "at least three reference training rows are required"
    );
    let mut poly_by_window = BTreeMap::<i64, Vec<&PolyTwoLegReportRow>>::new();
    for row in &loaded_poly.rows {
        if row.sample_phase == "M0" {
            poly_by_window
                .entry(row.window_start_ms)
                .or_default()
                .push(row);
        }
    }
    let mut training_volatility = Vec::with_capacity(training_rows.len());
    let mut protocol_versions = BTreeSet::new();
    let mut feature_versions = BTreeSet::new();
    for training in &training_rows {
        let candidates = poly_by_window
            .get(&training.window_start_ms)
            .context("reference training row has no exact M0 Poly source")?;
        ensure!(
            candidates.len() == 1,
            "reference training row does not have one exact M0 Poly source"
        );
        let source = candidates[0];
        ensure!(
            source.sample_time_ms == training.quote_sample_time_ms
                && source.target_markout_ms == training.target_ms,
            "reference training row and Poly source timestamps disagree"
        );
        let volatility = source
            .remaining_volatility_bps
            .context("reference training volatility is missing")?;
        ensure!(
            volatility.is_finite() && volatility >= 0.0,
            "reference training volatility is invalid"
        );
        ensure!(
            !source.protocol_version.is_empty() && !source.feature_version.is_empty(),
            "reference training protocol lineage is missing"
        );
        training_volatility.push(volatility);
        protocol_versions.insert(source.protocol_version.clone());
        feature_versions.insert(source.feature_version.clone());
    }
    ensure!(
        protocol_versions.len() == 1 && feature_versions.len() == 1,
        "reference training protocol lineage is not unique"
    );
    training_volatility.sort_by(f64::total_cmp);
    let volatility_low_upper_bps = frozen_quantile(&training_volatility, 1, 3);
    let volatility_mid_upper_bps = frozen_quantile(&training_volatility, 2, 3);
    ensure!(
        volatility_low_upper_bps.is_finite()
            && volatility_mid_upper_bps.is_finite()
            && volatility_low_upper_bps < volatility_mid_upper_bps,
        "reference training volatility cannot form strict tertiles"
    );
    let frozen_training_rate =
        training_rows.iter().map(|row| row.actual_up).sum::<f64>() / training_rows.len() as f64;
    ensure!(
        frozen_training_rate.is_finite() && (0.0..=1.0).contains(&frozen_training_rate),
        "reference training rate is invalid"
    );

    let identity = Lead5mFutureIdentityV1 {
        schema_version: "ten_minute_m0_lead5m_future_identity.v1".into(),
        validation_protocol_version: "ten_minute_m0_lead5m_future_oos.v1".into(),
        reference_dataset_id: reference.manifest.dataset_id,
        reference_manifest_sha256: sha256_prefixed(&manifest_bytes),
        core_csv_sha256: reference.manifest.core_csv_sha256,
        reference_poly_source_sha256: reference.manifest.poly_source_sha256,
        reference_poly_source_cutoff_ms: reference.manifest.poly_source_cutoff_ms,
        frozen_at_ms,
        horizon_ms: 600_000,
        max_capture_delay_ms: reference.manifest.build_config.max_capture_delay_ms,
        max_quote_age_ms: reference.manifest.build_config.max_quote_age_ms,
        max_spread,
        settlement_price_source: "AggTradeLast".into(),
        settlement_price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        protocol_version: protocol_versions.into_iter().next().expect("one protocol"),
        feature_version: feature_versions
            .into_iter()
            .next()
            .expect("one feature version"),
        fixed_half_probability: 0.5,
        frozen_training_rate,
        volatility_low_upper_bps,
        volatility_mid_upper_bps,
        requirements: requirements.clone(),
    };
    let identity_sha256 = sha256_prefixed(&serde_json::to_vec(&identity)?);
    let state_path = output_dir.join(LEAD5M_FUTURE_STATE_FILE);
    if state_path.exists() {
        let existing: Lead5mFutureStateV1 = serde_json::from_slice(&fs::read(&state_path)?)
            .context("invalid existing Lead5m future OOS state")?;
        ensure!(
            existing.identity == identity && existing.identity_sha256 == identity_sha256,
            "Lead5m future OOS state has a different frozen identity"
        );
        return Ok(existing);
    }

    let state = Lead5mFutureStateV1 {
        schema_version: "ten_minute_m0_lead5m_future_state.v1".into(),
        identity,
        identity_sha256: identity_sha256.clone(),
        consumed_event_ids: BTreeSet::new(),
        audited_source_row_sha256: BTreeSet::new(),
        rejection_counts: BTreeMap::new(),
        generation: 0,
    };
    let report = build_lead5m_future_report(&state.identity, &[]);
    trading_infra::storage::atomic_json::write_pretty_durable(
        &output_dir.join(LEAD5M_FUTURE_REPORT_FILE),
        &report,
    )?;
    trading_infra::storage::atomic_json::write_pretty_durable(&state_path, &state)?;
    Ok(state)
}

fn frozen_quantile(sorted: &[f64], numerator: usize, denominator: usize) -> f64 {
    let index = (sorted.len() - 1) * numerator / denominator;
    sorted[index]
}
