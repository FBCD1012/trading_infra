use super::*;

impl RuntimeState {
    pub(super) fn process_snapshot(
        &mut self,
        snapshot: LiquidityApiSnapshotV1,
        observed_at_ms: i64,
    ) -> anyhow::Result<()> {
        self.update_open_interest(&snapshot.snapshot.open_interest);
        let reservoir_snapshot = accumulate_snapshot_trades(
            &mut self.trade_reservoir,
            observed_at_ms,
            &snapshot.snapshot.recent_agg_trades,
        );
        let joint_path_frame = match self.joint_path_live_adapter.observe(
            &snapshot,
            &reservoir_snapshot,
            observed_at_ms,
            JointPathInputLimitsV1 {
                max_snapshot_age_ms: self.config.crowd_entry_forecast.max_snapshot_age_ms,
                max_orderbook_age_ms: self.config.liquidity.max_orderbook_age_ms,
                max_trade_age_ms: self.config.liquidity.max_signal_latency_ms,
                max_depth_behavior_age_ms: self.config.liquidity.max_signal_latency_ms,
            },
        )? {
            JointPathLiveFrameStatusV1::Ready(frame) => {
                self.joint_path_frame_recorder.append(&frame)?;
                Some(frame)
            }
            JointPathLiveFrameStatusV1::NotReady { .. }
            | JointPathLiveFrameStatusV1::DuplicateSlot => None,
        };
        let trades = snapshot
            .snapshot
            .recent_agg_trades
            .iter()
            .filter_map(|trade| {
                Some(SettlementTrade {
                    aggregate_trade_id: i64::try_from(trade.aggregate_trade_id?).ok()?,
                    event_ts_ms: trade.ts.timestamp_millis(),
                    price: trade.price,
                    source: "binance_agg_trade".to_owned(),
                    aggressive_buy: Some(trade.aggressive_buy),
                })
            })
            .collect::<Vec<_>>();
        self.settlement.observe_trades(trades)?;
        let settlement_report = self.settlement.dispatch_due(observed_at_ms)?;
        for stored in settlement_report.acknowledged_results {
            if stored.result_version == DUAL_SHADOW_RESULT_VERSION {
                // The dual-shadow adapter has already delivered the versioned row.
                // It is research-only and must not mutate either production lifecycle.
                continue;
            }
            if stored.result_version == JOINT_PATH_RESULT_VERSION {
                let result: CrowdEntryJointPathSettlementResultV1 =
                    serde_json::from_value(stored.result_json)
                        .context("invalid acknowledged Crowd Entry joint-path result")?;
                self.joint_path_probability_controller
                    .acknowledge_settlement(&result.signal.signal_id)?;
                self.joint_path_runtime_state_store.save(None)?;
                println!("{}", format_joint_path_settlement_line(&result));
                continue;
            }
            let result: CrowdEntryMonteCarloSettlementResult =
                serde_json::from_value(stored.result_json)
                    .context("invalid acknowledged Crowd Entry Monte Carlo result")?;
            record_acknowledged_probability_settlement(
                &mut self.probability_controller,
                &mut self.probability_journals,
                &self.runtime_state_store,
                &result,
            )?;
            self.active_contract
                .release_if_terminal(&result.contract_id, result.target_ts_ms);
            let failure_review = self.record_probability_analysis(&result)?;
            println!("{}", format_monte_carlo_settlement_line(&result));
            if let Some(review) = failure_review {
                println!("{review}");
            }
        }
        let lifecycle_clock_ms = observed_at_ms.max(snapshot.generated_at.timestamp_millis());
        handoff_due_probability_signal(
            &mut self.probability_controller,
            &mut self.probability_journals,
            &self.runtime_state_store,
            lifecycle_clock_ms,
        )?;
        self.active_contract.release_if_due(lifecycle_clock_ms);

        let market_data_ready = CrowdEntryMarketReadiness::from_snapshot(&snapshot, observed_at_ms)
            .is_ready(
                self.config.liquidity.max_signal_latency_ms,
                self.config.liquidity.max_orderbook_age_ms,
                self.config.crowd_entry_forecast.max_snapshot_age_ms,
            );
        let signal_ts_ms = snapshot.generated_at.timestamp_millis();
        self.emit_monte_carlo_heartbeat(signal_ts_ms);
        let dual_shadow_v6 = joint_path_frame
            .as_ref()
            .map(|frame| self.evaluate_joint_path_frame(&snapshot, frame))
            .transpose()?
            .flatten();
        let dual_shadow_v5_reuse = if market_data_ready
            && self.dual_shadow_controller.is_some()
            && let (Some(frame), Some(v6)) = (joint_path_frame.as_ref(), dual_shadow_v6)
        {
            self.evaluate_dual_shadow_frame(
                &snapshot,
                frame,
                &reservoir_snapshot,
                observed_at_ms,
                v6,
            )?
        } else {
            None
        };
        if self.config.crowd_entry_forecast.joint_path_mode == CrowdEntryJointPathMode::Formal {
            // Formal v6 is fail-closed: regardless of whether this slot was ready,
            // the legacy v5 contract path is never used as an implicit fallback.
            return Ok(());
        }
        let horizon = self.active_contract.horizon_for_signal(signal_ts_ms)?;
        let contract_start_ms = horizon.signal_ts_ms;
        let target_ts_ms = horizon.target_ts_ms;
        if !market_data_ready {
            return Ok(());
        }
        if let Some(contract_id) =
            restored_path_contract(&self.restored_paths, contract_start_ms).map(str::to_owned)
        {
            self.observe_path_display(&contract_id, &snapshot)?;
            return Ok(());
        }
        if self.recorder.contains_window(contract_start_ms)
            && self.contracts.get(contract_start_ms).is_none()
        {
            return Ok(());
        }
        if !self
            .monte_carlo_evaluation_gate
            .should_run(signal_ts_ms, MONTE_CARLO_EVALUATION_INTERVAL_MS)
        {
            return Ok(());
        }
        let feature_input = feature_observations(
            &snapshot,
            observed_at_ms,
            target_ts_ms,
            self.previous_oi,
            self.latest_oi,
        );
        let zones = plan_zones(
            &snapshot,
            self.config.crowd_entry_forecast.zone_half_width_bps,
        )?;
        let structural_zones = zones
            .iter()
            .map(|candidate| candidate.band)
            .collect::<Vec<_>>();
        let mut contract_candidates = Vec::with_capacity(zones.len());
        for candidate in zones {
            let features = extract_zone_features(
                &feature_input,
                &candidate.band,
                (self.config.crowd_entry_forecast.oi_stale_after_secs as i64).saturating_mul(1_000),
                self.config.crowd_entry_forecast.max_snapshot_age_ms,
            )?;
            let eligibility = CandidateEligibilityV1::from_features(&features);
            let source = candidate
                .sources
                .first()
                .copied()
                .context("candidate zone has no source")?;
            let zone_id = ZoneId::new(contract_start_ms, candidate.band, source)?;
            // Candidate zones are intentionally directionless until Monte Carlo
            // returns a valid probability distribution. This neutral value is
            // never persisted or displayed; ContractBook replaces it at the gate.
            let direction = ForecastDirection::Long;
            let draft = ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, direction),
                zone_id,
                zone: candidate.band,
                sources: candidate.sources,
                direction,
                crowd_probabilities: CrowdProbabilitiesV1::new(1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0)?,
                signal_ts_ms,
                window_start_ms: contract_start_ms,
                target_ts_ms,
                entry_price: snapshot.snapshot.liquidity_map.current_price,
            };
            contract_candidates.push(ContractCandidate {
                draft,
                eligibility,
                features,
            });
        }
        let batch = ContractCandidateBatch::new(contract_candidates)?;
        let monte_carlo_config = MonteCarloSimulationConfig {
            path_count: self.config.crowd_entry_forecast.monte_carlo_paths,
            batch_count: self.config.crowd_entry_forecast.monte_carlo_batches,
            step_secs: self.config.crowd_entry_forecast.monte_carlo_step_secs,
            advice_threshold: self
                .config
                .crowd_entry_forecast
                .monte_carlo_advice_threshold,
        };
        let min_recent_trades = self
            .config
            .crowd_entry_forecast
            .monte_carlo_min_recent_trades;
        let mut frozen_input = None;
        let mut frozen_diagnostics: Option<TradeReservoirDiagnosticsV1> = None;
        let mut frozen_final_probability: Option<FinalProbabilityEstimateV1> = None;
        let calibration_model = self.calibration_model.as_ref();
        let eligible_settlement_count = calibration_samples(self.analysis_store.samples()).len();
        self.latest_probability = None;
        let latest_probability = &mut self.latest_probability;
        let probability_controller = &mut self.probability_controller;
        let probability_journals = &mut self.probability_journals;
        let runtime_state_store = &self.runtime_state_store;
        let updates = self
            .contracts
            .observe_batch_with_probability_gate(batch, |primary| {
                let (observation_id, probability_observed_at_ms) =
                    probability_observation_identity(primary, primary.features.observed_at_ms);
                let simulation_seed = probability_controller.simulation_seed(&observation_id);
                let reusable = dual_shadow_v5_reuse
                    .as_ref()
                    .filter(|cached| cached.observation_id == observation_id);
                let (input, base_estimate) = if let Some(cached) = reusable {
                    (cached.input.clone(), cached.estimate.clone())
                } else {
                    let observation = monte_carlo_observation(
                        &snapshot,
                        primary,
                        reservoir_snapshot.trades.clone(),
                    );
                    let input = build_monte_carlo_input(observation, min_recent_trades)?;
                    let estimate =
                        simulate_order_flow_with_seed(&input, monte_carlo_config, simulation_seed)?;
                    (input, estimate)
                };
                if base_estimate.readiness
                    == crate::crowd_entry::monte_carlo::MonteCarloReadiness::NotReady
                {
                    return Ok(None);
                }
                let final_probability = reusable
                    .and_then(|cached| cached.final_probability.clone())
                    .map(Ok)
                    .unwrap_or_else(|| {
                        apply_probability_calibration(
                            base_estimate
                                .p_up
                                .context("ready Monte Carlo estimate is missing UP probability")?,
                            calibration_model,
                            eligible_settlement_count,
                        )
                    })?;
                *latest_probability = Some(final_probability.clone());
                let Some(probability_primary) =
                    directional_probability_primary(primary, &base_estimate)?
                else {
                    return Ok(None);
                };
                let path_context = crowd_path_context(&probability_primary, &structural_zones)?;
                let estimate = simulate_order_flow_with_path_seed(
                    &input,
                    monte_carlo_config,
                    &path_context,
                    simulation_seed,
                )?;
                let runtime_update = probability_controller.observe(ProbabilityRuntimeInputV1 {
                    observation_id,
                    observed_at_ms: probability_observed_at_ms,
                    entry_price: primary.draft.entry_price,
                    estimate: estimate.clone(),
                    monte_carlo_input: input.clone(),
                    path_context,
                    market_transmission: probability_market_transmission(
                        &probability_primary,
                        &estimate,
                    ),
                    structure_valid: probability_primary.features.inside_zone,
                    raw_opposite_evidence: raw_opposite_evidence(
                        probability_controller,
                        &probability_primary,
                    ),
                })?;
                record_probability_runtime_update(
                    probability_journals,
                    runtime_state_store,
                    probability_controller.lifecycle().state(),
                    &runtime_update,
                )?;
                let formal_direction = runtime_update_released_formal_signal(&runtime_update)
                    .map(|signal| signal.crowd_direction);
                let formal_released = formal_direction.is_some();
                let path_event = matches!(
                    &runtime_update,
                    RuntimeProbabilityUpdate::Lifecycle(LifecycleUpdate::PathEvent(_))
                        | RuntimeProbabilityUpdate::PairedReview {
                            lifecycle: LifecycleUpdate::PathEvent(_),
                            ..
                        }
                );
                if formal_released {
                    frozen_input = Some(input);
                    frozen_diagnostics = Some(reservoir_snapshot.diagnostics.clone());
                    frozen_final_probability = Some(final_probability);
                }
                Ok(
                    (formal_released || path_event).then_some(ProbabilityRegistrationV1 {
                        estimate,
                        formal_direction,
                    }),
                )
            })?;
        for update in updates {
            match update {
                ContractBookUpdate::Registered(registered) => {
                    let final_probability = frozen_final_probability
                        .as_ref()
                        .context("registered contract is missing frozen final probability")?;
                    self.frozen_probability = Some(final_probability.clone());
                    self.settlement.register_with_probability(
                        &registered,
                        final_probability,
                        observed_at_ms,
                        self.config.crowd_entry_forecast.max_settlement_lag_ms,
                    )?;
                    self.active_contract.arm(
                        registered.contract_id.as_str().to_owned(),
                        SignalHorizonV1 {
                            signal_ts_ms: registered.signal_ts_ms,
                            target_ts_ms: registered.target_ts_ms,
                        },
                    )?;
                    let row = ContractForecastCsvRow::from_registered(&registered)?;
                    let is_new = self.recorder.append(&row)?;
                    let estimate = registered
                        .monte_carlo
                        .as_ref()
                        .context("registered contract is missing frozen Monte Carlo output")?;
                    let input = frozen_input
                        .as_ref()
                        .context("registered contract is missing frozen Monte Carlo input")?;
                    let diagnostics = frozen_diagnostics.as_ref().context(
                        "registered contract is missing frozen trade reservoir diagnostics",
                    )?;
                    self.input_audit_recorder
                        .append(&MonteCarloInputAuditCsvRow::new(
                            registered.contract_id.as_str(),
                            registered.forecast_id.as_str(),
                            registered.signal_ts_ms,
                            registered.window_start_ms,
                            registered.target_ts_ms,
                            input,
                            diagnostics,
                            !registered.primary.features.oi_is_stale
                                && registered.primary.features.oi_change_pct.is_some(),
                        )?)?;
                    self.monte_carlo_recorder
                        .append(&MonteCarloProbabilityCsvRow::new(
                            registered.contract_id.as_str(),
                            registered.forecast_id.as_str(),
                            registered.signal_ts_ms,
                            registered.window_start_ms,
                            registered.target_ts_ms,
                            estimate,
                        )?)?;
                    self.crowd_path_probability_recorder.append(
                        &CrowdPathProbabilityCsvRow::new(
                            registered.contract_id.as_str(),
                            registered.forecast_id.as_str(),
                            registered.signal_ts_ms,
                            registered.window_start_ms,
                            registered.target_ts_ms,
                            estimate,
                        )?,
                    )?;
                    self.path_recorder.append(&PathCsvRow::from_candidate(
                        &registered,
                        &registered.primary,
                        PathRole::Primary,
                    )?)?;
                    for candidate in &registered.resonance {
                        self.path_recorder.append(&PathCsvRow::from_candidate(
                            &registered,
                            candidate,
                            PathRole::Resonance,
                        )?)?;
                    }
                    for candidate in &registered.initial_conflicts {
                        self.path_recorder.append(&PathCsvRow::from_candidate(
                            &registered,
                            candidate,
                            PathRole::Conflict,
                        )?)?;
                    }
                    if is_new {
                        println!(
                            "{}",
                            format_contract_card_with_input(
                                &self.config.futures_pair,
                                &registered,
                                observed_at_ms,
                                self.config
                                    .crowd_entry_forecast
                                    .monte_carlo_advice_threshold,
                                Some(diagnostics),
                            )
                        );
                    }
                }
                ContractBookUpdate::PathResonance { candidate, .. } => {
                    let registered = self
                        .contracts
                        .get(candidate.draft.window_start_ms)
                        .context("contract disappeared during resonance update")?
                        .clone();
                    self.path_recorder.append(&PathCsvRow::from_candidate(
                        &registered,
                        &candidate,
                        PathRole::Resonance,
                    )?)?;
                }
                ContractBookUpdate::PathConflict { candidate, .. } => {
                    let registered = self
                        .contracts
                        .get(candidate.draft.window_start_ms)
                        .context("contract disappeared during conflict update")?
                        .clone();
                    self.path_recorder.append(&PathCsvRow::from_candidate(
                        &registered,
                        &candidate,
                        PathRole::Conflict,
                    )?)?;
                }
            }
        }
        if let Some(contract) = self.contracts.get(contract_start_ms)
            && let Some(registration) = path_display_registration(contract)?
        {
            self.path_display.register(registration)?;
            let contract_id = contract.contract_id.as_str().to_owned();
            self.observe_path_display(&contract_id, &snapshot)?;
        }
        Ok(())
    }
}
