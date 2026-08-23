use super::*;

impl RuntimeState {
    pub(super) fn evaluate_joint_path_frame(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
    ) -> anyhow::Result<()> {
        self.joint_path_probability_controller
            .release_pending_tie_if_due(frame.end_ts_ms);
        if self
            .joint_path_probability_controller
            .formal_evaluation_complete()
        {
            return Ok(());
        }
        let Some(artifact) = self.joint_path_probability_controller.artifact().cloned() else {
            return Ok(());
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
                legacy_gates: JointPathLegacyGateSnapshotV1 {
                    market_transmission: false,
                    probability_gap: 0.0,
                    conservative_probability: 0.0,
                    batch_direction_agreement: 0.0,
                },
            })?;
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
        Ok(())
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
