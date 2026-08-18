use super::*;

pub(super) fn calibration_samples(
    samples: &[ProbabilityAnalysisSampleV1],
) -> Vec<CalibrationSampleV1> {
    samples
        .iter()
        .filter(|sample| {
            sample.simulation_version == MONTE_CARLO_VERSION
                && sample.timely
                && sample.event_up.is_some()
                && sample.raw_p_up.is_finite()
                && (0.0..=1.0).contains(&sample.raw_p_up)
        })
        .map(|sample| CalibrationSampleV1 {
            settlement_id: sample.settlement_id.clone(),
            target_ts_ms: sample.target_ts_ms,
            simulation_version: sample.simulation_version.clone(),
            timely: sample.timely,
            event_up: sample.event_up,
            raw_p_up: sample.raw_p_up,
        })
        .collect()
}

pub(super) fn probability_analysis_sample(
    result: &CrowdEntryMonteCarloSettlementResult,
    previous_settlement_target_ts_ms: Option<i64>,
) -> Option<ProbabilityAnalysisSampleV1> {
    let final_probability = result.final_probability.as_ref()?;
    let raw_p_up = result.monte_carlo.p_up?;
    let event_up = match result.event_direction.as_deref() {
        Some("up") => Some(true),
        Some("down") => Some(false),
        _ => None,
    };
    let parameters = &result.monte_carlo.parameter_snapshot;
    Some(ProbabilityAnalysisSampleV1 {
        settlement_id: result.settlement_id.clone(),
        signal_ts_ms: result.signal_ts_ms,
        target_ts_ms: result.target_ts_ms,
        timely: result.timely,
        simulation_version: result.monte_carlo.version.clone(),
        raw_p_up,
        final_p_up: final_probability.final_up,
        event_up,
        features: FailureFeatureSnapshotV1 {
            absorption: parameters.absorption,
            oi_change_pct: parameters.oi_change_pct,
            price_change_60s_bps: parameters.price_change_60s_bps,
            short_flow_net_qty: parameters.short_flow_net_qty,
            long_flow_net_qty: parameters.long_flow_net_qty,
            bid_change_pct_30s: parameters.bid_change_pct_30s,
            ask_change_pct_30s: parameters.ask_change_pct_30s,
            remaining_volatility_bps: parameters.remaining_volatility_bps,
            previous_settlement_target_ts_ms,
        },
    })
}

pub(super) fn raw_opposite_evidence(
    controller: &ProbabilityRuntimeController,
    primary: &ContractCandidate,
) -> RawOppositeEvidenceV1 {
    let original_direction = match controller.lifecycle().state() {
        LifecycleStateV1::Candidate(candidate) => Some(candidate.crowd_direction),
        LifecycleStateV1::ConflictReview(review) => Some(review.candidate.crowd_direction),
        LifecycleStateV1::DataHold(held) => Some(held.candidate.crowd_direction),
        LifecycleStateV1::Idle
        | LifecycleStateV1::FormalFrozen(_)
        | LifecycleStateV1::Cancelled(_)
        | LifecycleStateV1::Settled(_) => None,
    };
    let Some(original_direction) = original_direction else {
        return RawOppositeEvidenceV1::default();
    };
    let buy_acceleration = primary
        .features
        .aggressive_buy_acceleration
        .unwrap_or_default();
    let sell_acceleration = primary
        .features
        .aggressive_sell_acceleration
        .unwrap_or_default();
    let cvd = primary.features.cvd_delta_60s.unwrap_or_default();
    let price_change = primary.features.price_change_60s_bps.unwrap_or_default();
    let opposite_flow = match original_direction {
        ForecastDirection::Long => sell_acceleration > buy_acceleration,
        ForecastDirection::Short => buy_acceleration > sell_acceleration,
    };
    let opposite_cvd = match original_direction {
        ForecastDirection::Long => cvd < 0.0,
        ForecastDirection::Short => cvd > 0.0,
    };
    let opposite_depth = matches!(
        (original_direction, primary.features.depth_pressure),
        (
            ForecastDirection::Long,
            crate::liquidity::domain::types::DepthPressure::SellStrengthening
        ) | (
            ForecastDirection::Short,
            crate::liquidity::domain::types::DepthPressure::BuyStrengthening
        )
    );
    let original_transmission_failed = match original_direction {
        ForecastDirection::Long => price_change <= 0.0,
        ForecastDirection::Short => price_change >= 0.0,
    };
    RawOppositeEvidenceV1 {
        aggressive_flow_reversed: opposite_flow,
        cvd_reversed_or_collapsed: opposite_cvd,
        zone_reclaimed_or_lost: !primary.features.inside_zone,
        depth_absorption_or_migration: opposite_depth,
        oi_price_support: primary
            .features
            .oi_change_pct
            .is_some_and(|change| change > 0.0 && opposite_cvd),
        original_transmission_failed,
    }
}

pub(super) fn runtime_update_released_formal_signal(
    update: &RuntimeProbabilityUpdate,
) -> Option<&crate::crowd_entry::signal_lifecycle::FormalSignalV1> {
    match update {
        RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::FormalReleased(signal))
        | RuntimeProbabilityUpdate::PairedReview {
            lifecycle: LifecycleUpdate::FormalReleased(signal),
            ..
        } => Some(signal),
        RuntimeProbabilityUpdate::NotReady(_)
        | RuntimeProbabilityUpdate::Lifecycle(_)
        | RuntimeProbabilityUpdate::PairedReview { .. } => None,
    }
}

pub(super) fn record_acknowledged_probability_settlement(
    controller: &mut ProbabilityRuntimeController,
    journals: &mut ProbabilityRuntimeJournals,
    state_store: &RuntimeStateStore,
    result: &CrowdEntryMonteCarloSettlementResult,
) -> anyhow::Result<RuntimeProbabilityUpdate> {
    let expected_contract_id = ContractId::new(result.signal_ts_ms, result.target_ts_ms);
    ensure!(
        result.contract_id == expected_contract_id.as_str(),
        "acknowledged Crowd Entry contract identity changed"
    );
    let expected_settlement_id = SettlementId::new(
        SettlementLane::CrowdEntryForecast,
        expected_contract_id.as_str(),
    )?;
    ensure!(
        result.settlement_id == expected_settlement_id.as_str(),
        "acknowledged Crowd Entry settlement identity changed"
    );
    let expected_signal_id = format!(
        "crowd-entry-formal:v1:{}:{}",
        result.signal_ts_ms, result.target_ts_ms
    );
    let matches_current = controller
        .lifecycle()
        .formal_signal()
        .is_some_and(|signal| {
            signal.signal_id == expected_signal_id
                && signal.signal_ts_ms == result.signal_ts_ms
                && signal.target_ts_ms == result.target_ts_ms
        });
    let update = if matches_current {
        controller.settle(result.settlement_id.as_str())?
    } else {
        RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::Settled(SettledSignalV1 {
            signal_id: expected_signal_id,
            settlement_id: result.settlement_id.clone(),
        }))
    };
    record_probability_runtime_update(
        journals,
        state_store,
        controller.lifecycle().state(),
        &update,
    )?;
    Ok(update)
}

pub(super) fn handoff_due_probability_signal(
    controller: &mut ProbabilityRuntimeController,
    journals: &mut ProbabilityRuntimeJournals,
    state_store: &RuntimeStateStore,
    observed_at_ms: i64,
) -> anyhow::Result<bool> {
    let due = controller
        .lifecycle()
        .formal_signal()
        .is_some_and(|signal| observed_at_ms >= signal.target_ts_ms);
    if !due {
        return Ok(false);
    }
    let update = controller.handoff_to_settlement(observed_at_ms)?;
    record_probability_runtime_update(
        journals,
        state_store,
        controller.lifecycle().state(),
        &update,
    )?;
    Ok(true)
}

pub(super) fn record_probability_runtime_update(
    journals: &mut ProbabilityRuntimeJournals,
    state_store: &RuntimeStateStore,
    state: &LifecycleStateV1,
    update: &RuntimeProbabilityUpdate,
) -> anyhow::Result<()> {
    if let RuntimeProbabilityUpdate::NotReady(_) = update {
        return Ok(());
    }
    if let RuntimeProbabilityUpdate::PairedReview { comparison, .. } = update {
        append_probability_event(
            &mut journals.probability_paths_journal,
            &format!("paired-review:{}", comparison.seed),
            "paired_conflict_review",
            comparison.as_ref(),
        )?;
    }
    let lifecycle = match update {
        RuntimeProbabilityUpdate::Lifecycle(lifecycle)
        | RuntimeProbabilityUpdate::PairedReview { lifecycle, .. } => lifecycle,
        RuntimeProbabilityUpdate::NotReady(_) => unreachable!(),
    };
    match lifecycle {
        LifecycleUpdate::CandidateCreated(candidate) => append_probability_event(
            &mut journals.candidate_events_journal,
            &format!("{}:created", candidate.candidate_id),
            "candidate_created",
            candidate,
        )?,
        LifecycleUpdate::CandidateUpdated(candidate) => append_probability_event(
            &mut journals.candidate_events_journal,
            &format!(
                "{}:updated:{}",
                candidate.candidate_id, candidate.latest.observation_id
            ),
            "candidate_updated",
            candidate,
        )?,
        LifecycleUpdate::ConflictReviewRequested(request) => append_probability_event(
            &mut journals.candidate_events_journal,
            &request.reverse_event_id,
            "conflict_review_requested",
            request,
        )?,
        LifecycleUpdate::CandidateCancelled {
            candidate_id,
            reason,
        } => append_probability_event(
            &mut journals.candidate_events_journal,
            &format!("{candidate_id}:cancelled"),
            "candidate_cancelled",
            &serde_json::json!({"candidate_id": candidate_id, "reason": reason}),
        )?,
        LifecycleUpdate::FormalReleased(signal) => append_probability_event(
            &mut journals.formal_signals_journal,
            &signal.signal_id,
            "formal_signal_released",
            signal,
        )?,
        LifecycleUpdate::PathEvent(event) => append_probability_event(
            &mut journals.path_events_journal,
            &format!("{}:{}", event.signal_id, event.reverse_event_id),
            "formal_signal_path_event",
            event,
        )?,
        LifecycleUpdate::SettlementHandedOff(handoff) => append_probability_event(
            &mut journals.formal_signals_journal,
            &format!("{}:settlement-handoff", handoff.signal_id),
            "formal_signal_handed_off_to_settlement",
            handoff,
        )?,
        LifecycleUpdate::Settled(settled) => append_probability_event(
            &mut journals.settlements_journal,
            &settled.settlement_id,
            "formal_signal_settled",
            settled,
        )?,
        LifecycleUpdate::None | LifecycleUpdate::DataHeld | LifecycleUpdate::DataRecovered => {}
    }
    state_store.save(state)?;
    Ok(())
}

pub(super) fn append_probability_event(
    journal: &mut EventJournal,
    event_id: &str,
    event_type: &str,
    payload: &impl serde::Serialize,
) -> anyhow::Result<()> {
    let event = VersionedJournalEventV1::new(
        event_id,
        event_type,
        serde_json::to_value(payload).context("serialize probability lifecycle event")?,
    )?;
    journal.append(&event)?;
    Ok(())
}
