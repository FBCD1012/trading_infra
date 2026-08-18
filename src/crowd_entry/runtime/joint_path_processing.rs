use super::*;

impl RuntimeState {
    pub(super) fn evaluate_joint_path_frame(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
    ) -> anyhow::Result<Option<DualShadowRuntimeModelInputV1>> {
        self.joint_path_probability_controller
            .release_pending_tie_if_due(frame.end_ts_ms);
        if self
            .joint_path_probability_controller
            .formal_evaluation_complete()
        {
            return Ok(None);
        }
        let Some(artifact) = self.joint_path_probability_controller.artifact().cloned() else {
            return Ok(self.dual_shadow_controller.as_ref().map(|_| {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V6,
                    vec!["joint-path artifact is unavailable".to_owned()],
                    None,
                    None,
                    0,
                )
            }));
        };
        let candidate_id = format!(
            "{}:{}:{}",
            frame.sequence_id, frame.frame_index, frame.end_ts_ms
        );
        let seed = joint_path_runtime_seed(
            &artifact.protocol_version,
            &artifact.artifact_id,
            &candidate_id,
            frame.end_ts_ms,
        );
        let path_context = joint_path_context_from_t0(
            snapshot,
            frame,
            self.config.crowd_entry_forecast.zone_half_width_bps,
        )?;
        let estimate = simulate_joint_paths_with_path_context(
            &artifact,
            frame,
            JointPathSimulationConfig {
                paths: self.config.crowd_entry_forecast.monte_carlo_paths,
                ..JointPathSimulationConfig::default()
            },
            seed,
            path_context,
        )?;
        let update = self
            .joint_path_probability_controller
            .observe(JointPathRuntimeInputV1 {
                candidate_id: candidate_id.clone(),
                observed_at_ms: frame.end_ts_ms,
                entry_price: frame.mid_price,
                estimate,
                input_fresh: true,
                frame_valid: true,
                // These values document that v6 release does not consult the
                // legacy confirmation gates. They are intentionally pessimistic.
                legacy_gates: JointPathLegacyGateSnapshotV1 {
                    market_transmission: false,
                    probability_gap: 0.0,
                    conservative_probability: 0.0,
                    batch_direction_agreement: 0.0,
                },
            })?;
        let dual_evaluation = self.dual_shadow_controller.as_ref().map(|_| match &update {
            JointPathRuntimeUpdateV1::Shadow(snapshot)
            | JointPathRuntimeUpdateV1::PendingTie(snapshot) => {
                DualShadowRuntimeModelInputV1::ready(
                    ShadowModelKindV1::V6,
                    snapshot.raw_p_up,
                    snapshot.calibrated_p_up,
                    Some(snapshot.artifact_id.clone()),
                    Some(artifact.calibration.state),
                    snapshot.evaluation_latency_ms,
                )
            }
            JointPathRuntimeUpdateV1::NotReady(blockers) => {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V6,
                    blockers.clone(),
                    Some(artifact.artifact_id.clone()),
                    Some(artifact.calibration.state),
                    0,
                )
            }
            JointPathRuntimeUpdateV1::Off => DualShadowRuntimeModelInputV1::not_ready(
                ShadowModelKindV1::V6,
                vec!["joint-path runtime is off".to_owned()],
                Some(artifact.artifact_id.clone()),
                Some(artifact.calibration.state),
                0,
            ),
            JointPathRuntimeUpdateV1::FormalFrozen(_)
            | JointPathRuntimeUpdateV1::AlreadyFrozen(_) => {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V6,
                    vec!["joint-path runtime is not in shadow evaluation state".to_owned()],
                    Some(artifact.artifact_id.clone()),
                    Some(artifact.calibration.state),
                    0,
                )
            }
        });
        match update {
            JointPathRuntimeUpdateV1::Shadow(snapshot) => {
                self.joint_path_recorder.append_snapshot(
                    &artifact.protocol_version,
                    &candidate_id,
                    frame.end_ts_ms,
                    frame.mid_price,
                    artifact.calibration.state,
                    "shadow",
                    &snapshot,
                )?;
            }
            JointPathRuntimeUpdateV1::PendingTie(snapshot) => {
                self.joint_path_recorder.append_snapshot(
                    &artifact.protocol_version,
                    &candidate_id,
                    frame.end_ts_ms,
                    frame.mid_price,
                    artifact.calibration.state,
                    "pending_tie",
                    &snapshot,
                )?;
            }
            JointPathRuntimeUpdateV1::FormalFrozen(signal) => {
                self.settlement.register_joint_path(
                    &signal,
                    frame.end_ts_ms,
                    self.config.crowd_entry_forecast.max_settlement_lag_ms,
                )?;
                let is_new = self.joint_path_recorder.append_frozen(&signal)?;
                self.joint_path_runtime_state_store.save(Some(&signal))?;
                if is_new {
                    println!(
                        "{}",
                        format_joint_path_freeze_card(&self.config.futures_pair, &signal)
                    );
                }
            }
            JointPathRuntimeUpdateV1::Off
            | JointPathRuntimeUpdateV1::NotReady(_)
            | JointPathRuntimeUpdateV1::AlreadyFrozen(_) => {}
        }
        Ok(dual_evaluation)
    }

    pub(super) fn evaluate_dual_shadow_frame(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
        reservoir: &TradeReservoirSnapshotV1,
        observed_at_ms: i64,
        v6: DualShadowRuntimeModelInputV1,
    ) -> anyhow::Result<Option<DualShadowV5ReuseV1>> {
        let zones = plan_zones(
            snapshot,
            self.config.crowd_entry_forecast.zone_half_width_bps,
        )?;
        let Some(zone) = zones.iter().min_by(|left, right| {
            (left.band.center - frame.mid_price)
                .abs()
                .total_cmp(&(right.band.center - frame.mid_price).abs())
        }) else {
            return Ok(None);
        };
        let target_ts_ms = frame
            .end_ts_ms
            .checked_add(600_000)
            .context("dual-shadow target timestamp overflow")?;
        let feature_input = feature_observations(
            snapshot,
            observed_at_ms,
            target_ts_ms,
            self.previous_oi,
            self.latest_oi,
        );
        let features = extract_zone_features(
            &feature_input,
            &zone.band,
            (self.config.crowd_entry_forecast.oi_stale_after_secs as i64).saturating_mul(1_000),
            self.config.crowd_entry_forecast.max_snapshot_age_ms,
        )?;
        let source = zone
            .sources
            .first()
            .copied()
            .context("dual-shadow structural zone has no source")?;
        let zone_id = ZoneId::new(frame.end_ts_ms, zone.band, source)?;
        let primary = ContractCandidate {
            draft: ForecastDraft {
                forecast_id: ForecastId::new(&zone_id, ForecastDirection::Long),
                zone_id,
                zone: zone.band,
                sources: zone.sources.clone(),
                direction: ForecastDirection::Long,
                crowd_probabilities: CrowdProbabilitiesV1::new(1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0)?,
                signal_ts_ms: frame.end_ts_ms,
                window_start_ms: frame.end_ts_ms,
                target_ts_ms,
                entry_price: frame.mid_price,
            },
            eligibility: CandidateEligibilityV1::from_features(&features),
            features,
        };
        let input = build_monte_carlo_input(
            monte_carlo_observation(snapshot, &primary, reservoir.trades.clone()),
            self.config
                .crowd_entry_forecast
                .monte_carlo_min_recent_trades,
        )?;
        let (observation_id, _) = probability_observation_identity(&primary, frame.end_ts_ms);
        let seed = self.probability_controller.simulation_seed(&observation_id);
        let started = Instant::now();
        let estimate = simulate_order_flow_with_seed(
            &input,
            MonteCarloSimulationConfig {
                path_count: self.config.crowd_entry_forecast.monte_carlo_paths,
                batch_count: self.config.crowd_entry_forecast.monte_carlo_batches,
                step_secs: self.config.crowd_entry_forecast.monte_carlo_step_secs,
                advice_threshold: self
                    .config
                    .crowd_entry_forecast
                    .monte_carlo_advice_threshold,
            },
            seed,
        )?;
        let evaluation_latency_ms =
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let mut reusable_final_probability = None;
        let v5 =
            if estimate.readiness == crate::crowd_entry::monte_carlo::MonteCarloReadiness::Ready {
                let raw_p_up = estimate
                    .p_up
                    .context("ready dual-shadow v5 estimate is missing UP probability")?;
                let final_probability = apply_probability_calibration(
                    raw_p_up,
                    self.calibration_model.as_ref(),
                    calibration_samples(self.analysis_store.samples()).len(),
                )?;
                reusable_final_probability = Some(final_probability.clone());
                DualShadowRuntimeModelInputV1::ready(
                    ShadowModelKindV1::V5,
                    raw_p_up,
                    Some(final_probability.final_up),
                    Some(
                        final_probability
                            .calibration_version
                            .clone()
                            .unwrap_or_else(|| final_probability.simulation_version.clone()),
                    ),
                    None,
                    evaluation_latency_ms,
                )
            } else {
                DualShadowRuntimeModelInputV1::not_ready(
                    ShadowModelKindV1::V5,
                    estimate.blockers.clone(),
                    Some(estimate.version.clone()),
                    None,
                    evaluation_latency_ms,
                )
            };
        let ttl_ms = i64::try_from(
            self.config
                .crowd_entry_forecast
                .dual_shadow_opportunity_ttl_secs,
        )
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000);
        let controller = self
            .dual_shadow_controller
            .as_ref()
            .context("dual-shadow controller disappeared")?;
        let episode_id = controller
            .state()
            .opportunity
            .as_ref()
            .filter(|opportunity| {
                opportunity.status == DualShadowOpportunityStatusV1::Active
                    && frame.end_ts_ms < opportunity.expires_at_ms
            })
            .map(|opportunity| opportunity.episode_id.clone())
            .unwrap_or_else(|| format!("{}:{}", frame.sequence_id, frame.end_ts_ms));
        let runtime_frame = DualShadowRuntimeFrameV1 {
            candidate: DualShadowCandidateV1 {
                episode_id,
                symbol: self.config.futures_pair.clone(),
                observed_at_ms: frame.end_ts_ms,
                expires_at_ms: frame.end_ts_ms.saturating_add(ttl_ms),
                trigger_price: frame.mid_price,
            },
            v5,
            v6,
            session: dual_shadow_session(frame.end_ts_ms).to_owned(),
            volatility_bucket: dual_shadow_volatility_bucket(frame.realized_volatility).to_owned(),
            data_quality: frame.data_quality,
            depth_behavior: snapshot.snapshot.depth_behavior.clone(),
        };
        let update = self
            .dual_shadow_controller
            .as_mut()
            .context("dual-shadow controller disappeared")?
            .observe(runtime_frame)?;
        let state = self
            .dual_shadow_controller
            .as_ref()
            .context("dual-shadow controller disappeared")?
            .state();
        self.dual_shadow_runtime_state_store
            .as_ref()
            .context("dual-shadow state store disappeared")?
            .save(state)?;
        let recorder = self
            .dual_shadow_recorder
            .as_mut()
            .context("dual-shadow recorder disappeared")?;
        for evaluation in &update.evaluations {
            recorder.append_evaluation(evaluation)?;
        }
        for freeze in &update.state_update.new_model_freezes {
            recorder.append_first_ready(freeze)?;
            self.settlement.register_dual_shadow_first_ready(
                freeze,
                observed_at_ms,
                self.config.crowd_entry_forecast.max_settlement_lag_ms,
            )?;
        }
        if let Some(comparison) = update.state_update.new_comparison.as_ref() {
            recorder.append_comparison(comparison)?;
            self.settlement.register_dual_shadow_comparison(
                comparison,
                observed_at_ms,
                self.config.crowd_entry_forecast.max_settlement_lag_ms,
            )?;
        }
        Ok(Some(DualShadowV5ReuseV1 {
            observation_id,
            input,
            estimate,
            final_probability: reusable_final_probability,
        }))
    }

    pub(super) fn emit_monte_carlo_heartbeat(&mut self, observed_at_ms: i64) {
        if self
            .heartbeat_log_gate
            .should_run(observed_at_ms, MONTE_CARLO_HEARTBEAT_INTERVAL_MS)
        {
            println!(
                "{}",
                format_runtime_probability_heartbeat_line(
                    self.probability_controller.lifecycle().state(),
                    self.latest_probability.as_ref(),
                    self.frozen_probability.as_ref(),
                )
            );
        }
    }

    pub(super) fn record_probability_analysis(
        &mut self,
        result: &CrowdEntryMonteCarloSettlementResult,
    ) -> anyhow::Result<Option<String>> {
        let previous_target = self
            .analysis_store
            .samples()
            .iter()
            .filter(|sample| sample.target_ts_ms < result.target_ts_ms)
            .map(|sample| sample.target_ts_ms)
            .max();
        let Some(sample) = probability_analysis_sample(result, previous_target) else {
            return Ok(None);
        };
        if !self.analysis_store.append(sample.clone())? {
            return Ok(None);
        }
        let samples = calibration_samples(self.analysis_store.samples());
        if samples.len() >= 50
            && samples.len() % 10 == 0
            && let Some(model) = fit_probability_calibration(&samples)?
        {
            persist_probability_calibration_model(&self.calibration_model_path, &model)?;
            self.calibration_model = Some(model);
        }
        Ok(format_failure_review(&sample, self.analysis_store.report()))
    }

    pub(super) fn observe_path_display(
        &mut self,
        contract_id: &str,
        snapshot: &LiquidityApiSnapshotV1,
    ) -> anyhow::Result<()> {
        let observation = path_display_observation(snapshot);
        let _ = self.path_display.observe(contract_id, observation)?;
        Ok(())
    }
}
