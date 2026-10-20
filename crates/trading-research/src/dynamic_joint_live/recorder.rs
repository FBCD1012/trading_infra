use super::bundle::FrozenDynamic;
use super::model::FrozenEnhancement;
use crate::fixed_joint_oos::Prediction;
use crate::live_range_depth::{project_range_depth, ReceivedRangeDepth};
use crate::{
    fixed_joint_oos::{durable_append, read_ledger, JointOos},
    joint_microstructure_rebuild::live_wall::{check_seal, score, seal},
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use trading_infra::storage::{
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

pub struct LiveDynamic {
    pub model: FrozenEnhancement,
    pub history: RangeHistory,
    pub predictions: Vec<Value>,
    ledger: IdempotentCsvLedger,
    output: PathBuf,
    pub rejected_late: usize,
}
impl LiveDynamic {
    pub fn open(artifact: &Path, output: &Path, original: &JointOos) -> Result<Self> {
        let model = FrozenEnhancement::load(artifact)?;
        ensure!(
            model.identity() == original.model_sha256
                && original.process_started_ms > model.frozen_at_ms(),
            "DYNAMIC_ORIGINAL_IDENTITY"
        );
        std::fs::create_dir_all(output)?;
        let identity = json!({"schema":model.schema(),"model":model.identity(),
            "build":original.build,"feature_protocol":model.feature_protocol(),"actionable":false});
        let path = output.join("identity.json");
        if path.exists() {
            ensure!(
                atomic_json::read::<Value>(&path)? == identity,
                "DYNAMIC_OOS_IDENTITY_CHANGED"
            );
        } else {
            atomic_json::write_pretty_durable_new(&path, &identity)?;
        }
        let predictions: Vec<Value> = read_ledger(&output.join("predictions.csv"))?;
        let mut seen = std::collections::BTreeSet::new();
        for row in &predictions {
            check_seal(row)?;
            let id = row["event_id"].as_str().context("DYNAMIC_RECORD_ID")?;
            ensure!(seen.insert(id), "DYNAMIC_DUPLICATE_RECORD");
            let p = original
                .predictions
                .iter()
                .find(|p| p.event_id == id)
                .context("DYNAMIC_ORPHAN_RECORD")?;
            let phases = if row["range_phases"].is_array() {
                Ok(serde_json::from_value(row["range_phases"].clone())?)
            } else {
                Err(anyhow::anyhow!(
                    "{}",
                    row["range_rejection"]
                        .as_str()
                        .context("RANGE_RECOVERY_REASON")?
                ))
            };
            let mut expected = model.prediction_row(
                p,
                phases,
                row["prediction_time_ms"]
                    .as_i64()
                    .context("DYNAMIC_RECORD_CLOCK")?,
            )?;
            expected["phase_audit"] = row["phase_audit"].clone();
            seal(&mut expected)?;
            ensure!(&expected == row, "DYNAMIC_RECOVERY_RECOMPUTE_MISMATCH");
        }
        let ledger = IdempotentCsvLedger::open(
            output.join("predictions.csv"),
            "event_id,record_json",
            CsvHeaderPolicy::WriteIfMissing,
            "event_id",
        )?;
        Ok(Self {
            model,
            history: RangeHistory::default(),
            predictions,
            ledger,
            output: output.into(),
            rejected_late: 0,
        })
    }
    pub fn record(&mut self, p: &Prediction, clock: impl Fn() -> i64) -> Result<()> {
        if self.ledger.contains(&p.event_id) {
            return Ok(());
        }
        let decision = clock();
        if decision > p.window_start_ms + 182000 {
            self.rejected_late += 1;
            return Ok(());
        }
        let mut row = self.model.prediction_row(
            p,
            self.history
                .phases(p.window_start_ms, p.source_run_id.as_deref()),
            decision,
        )?;
        // Keep actual received evidence even when partial/invalid, not merely its reason.
        row["phase_audit"] = json!([0, 120000, 180000].map(|off| {
            self.history
                .history
                .iter()
                .rev()
                .find(|s| s.received_at_ms <= p.window_start_ms + off)
        }));
        let completed = clock();
        if completed > p.window_start_ms + 182000 {
            self.rejected_late += 1;
            return Ok(());
        }
        row["prediction_time_ms"] = json!(completed);
        seal(&mut row)?;
        if durable_append(
            &mut self.ledger,
            &self.output.join("predictions.csv"),
            &p.event_id,
            &row,
        )? {
            tracing::info!(event_code="joint.dynamic.prediction_frozen",event_id=%p.event_id,
                model_id=%self.model.identity(),route=%row["route"],dynamic_weight=%row["dynamic_weight"],
                input_rejection=%row["input_rejection"],
                phase_diagnostics=%json!(crate::live_range_depth::recorded_phase_diagnostics(&row)),
                "frozen dynamic research prediction");
            self.predictions.push(row);
        }
        Ok(())
    }
    pub fn report(&self, original: &JointOos) -> Result<Value> {
        let mut r = score(&self.predictions, &original.settlements)?;
        r["schema_version"] = json!(self.model.schema());
        r["model_sha256"] = json!(self.model.identity());
        r["model_label"] = json!(self.model.label());
        r["enhancement_scored"] = r["wall_scored"].clone();
        r["trade_eligible"] = json!(self
            .predictions
            .iter()
            .filter(|r| r["trade_eligible"] == true)
            .count());
        r["original_without_candidate"] =
            json!(original.predictions.len() - self.predictions.len());
        r["rejected_late_this_run"] = json!(self.rejected_late);
        r["range_eligible"] = json!(self
            .predictions
            .iter()
            .filter(|r| r["range_eligible"] == true)
            .count());
        let mut reasons = BTreeMap::<String, usize>::new();
        for p in &self.predictions {
            if let Some(reason) = p["input_rejection"].as_str() {
                *reasons.entry(reason.into()).or_default() += 1;
            }
        }
        r["input_rejections"] = json!(reasons);
        let mut phase_reasons = BTreeMap::<String, usize>::new();
        for row in &self.predictions {
            for phase in crate::live_range_depth::recorded_phase_diagnostics(row) {
                if let Some(reason) = phase.rejection {
                    *phase_reasons
                        .entry(format!("{}:{reason}", phase.phase))
                        .or_default() += 1;
                }
            }
        }
        r["range_phase_rejections"] = json!(phase_reasons);
        r["latest_range_phase_diagnostics"] = json!(self
            .predictions
            .last()
            .map(crate::live_range_depth::recorded_phase_diagnostics));
        r["future_oos"] = json!(true);
        r["actionable"] = json!(false);
        r["source_parity_verified"] = json!(false);
        atomic_json::write_pretty_durable(&self.output.join("report.json"), &r)?;
        Ok(r)
    }
}

pub fn prediction_row(
    model: &FrozenDynamic,
    p: &Prediction,
    phases: Result<Vec<ReceivedRangeDepth>>,
    decision: i64,
) -> Result<Value> {
    ensure!(
        p.model_sha256 == model.identity
            && !p.actionable
            && !p.calibrated
            && p.window_start_ms > model.frozen_at_ms
            && p.window_start_ms % 600000 == 0
            && p.target_settlement_ms == p.window_start_ms + 600000
            && (p.window_start_ms + 181000..=p.window_start_ms + 182000).contains(&decision)
            && p.prediction_time_ms <= decision,
        "DYNAMIC_PREDICTION_IDENTITY_OR_CLOCK"
    );
    ensure!(
        p.interactive_probability.is_finite() && (0.0..=1.).contains(&p.interactive_probability),
        "DYNAMIC_BASE_PROBABILITY"
    );
    let x = p.dynamic_inputs.as_ref();
    let depth = phases
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))
        .and_then(|v| {
            verify_producer(v, p.source_run_id.as_deref())?;
            project_range_depth(v, p.window_start_ms, "BTCUSDT", 60000)
        });
    let inferred = if let Some(x) = x {
        ensure!(
            x.len() == 103
                && x[0].to_bits() == p.interactive_probability.to_bits()
                && p.dynamic_input_rejection.is_none(),
            "DYNAMIC_INPUT_IDENTITY"
        );
        model.model.predict_dynamic(
            x,
            depth.as_ref().ok(),
            depth.as_ref().err().map(ToString::to_string),
        )?
    } else {
        let reason = p
            .dynamic_input_rejection
            .as_ref()
            .context("DYNAMIC_INPUTS_MISSING_WITHOUT_REASON")?;
        crate::historical_dynamic_enhancement::DynamicInference {
            base: p.interactive_probability,
            expert: p.interactive_probability,
            probability: p.interactive_probability,
            weight: 0.,
            eligible: false,
            rejection: Some(reason.clone()),
        }
    };
    let route = if x.is_none() {
        "ORIGINAL_TRADE_INPUT_UNAVAILABLE"
    } else if !inferred.eligible {
        "ORIGINAL_RANGE_INPUT_UNAVAILABLE"
    } else if inferred.weight == 0. {
        "ORIGINAL_DYNAMIC_GATE_ZERO"
    } else {
        "DYNAMIC_TRADE_RANGE_ENHANCEMENT"
    };
    let mut row = json!({"schema_version":"joint_full_range_dynamic_oos.v1","event_id":p.event_id,
        "model_sha256":model.identity,"feature_protocol":super::bundle::FEATURE_PROTOCOL,
        "window_start_ms":p.window_start_ms,"target_ms":p.target_settlement_ms,"prediction_time_ms":decision,
        "session_id":p.session_id,"run_id":p.run_id,"source_run_id":p.source_run_id,
        "original":[inferred.base,1.-inferred.base,0.],"final":[inferred.probability,1.-inferred.probability,0.],
        "expert_probability":if inferred.eligible {Some(inferred.expert)}else{None},
        "dynamic_weight":inferred.weight,"range_eligible":depth.is_ok(),"route":route,
        "input_rejection":inferred.rejection,"inputs":x,"range_phases":phases.as_ref().ok(),
        "range_rejection":depth.as_ref().err().map(ToString::to_string),
        "range_features":depth.as_ref().ok(),"source_parity_verified":false,"actionable":false});
    row["decision"] =
        crate::joint_microstructure_rebuild::live_wall_display::decision_metadata(&row);
    Ok(row)
}

fn verify_producer(phases: &[ReceivedRangeDepth], source_run: Option<&str>) -> Result<()> {
    let source_run = source_run
        .filter(|run| !run.trim().is_empty())
        .context("RANGE_SOURCE_IDENTITY_MISSING")?;
    ensure!(
        phases.iter().all(|s| s
            .source_run_id
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())),
        "RANGE_SOURCE_IDENTITY_MISSING"
    );
    ensure!(
        phases.len() == 3
            && phases
                .iter()
                .all(|s| s.source_run_id.as_deref() == Some(source_run)),
        "RANGE_TRADE_SOURCE_MISMATCH"
    );
    Ok(())
}

#[derive(Default)]
pub struct RangeHistory {
    history: VecDeque<ReceivedRangeDepth>,
    invalid: BTreeMap<i64, String>,
}
impl RangeHistory {
    pub fn ingest_polled(
        &mut self,
        poll: impl FnOnce() -> (Vec<ReceivedRangeDepth>, bool, bool),
        clock: impl FnOnce() -> i64,
    ) {
        let (batch, failed, overflow) = poll();
        // A producer can enqueue while the consumer drains; timestamp after the drain.
        let now = clock();
        self.ingest(batch, failed, overflow, now);
    }
    pub fn ingest(
        &mut self,
        batch: Vec<ReceivedRangeDepth>,
        failed: bool,
        overflow: bool,
        now: i64,
    ) {
        let start = now.div_euclid(600000) * 600000;
        if failed || overflow {
            // A failure just before the next T0 must not let that window reuse
            // pre-failure depth. Conservative clearing also covers unknown
            // ordering of failure flags relative to this bounded poll batch.
            self.history.clear();
            self.invalid.insert(
                start,
                if overflow {
                    "RANGE_POLL_OVERFLOW"
                } else {
                    "RANGE_POLL_FAILED"
                }
                .into(),
            );
            return;
        }
        for row in batch {
            if row.received_at_ms > now
                || self
                    .history
                    .back()
                    .is_some_and(|p| p.received_at_ms > row.received_at_ms)
            {
                self.invalid.insert(start, "RANGE_RECEIPT_CLOCK".into());
                continue;
            }
            self.history.push_back(row);
        }
        while self
            .history
            .front()
            .is_some_and(|p| p.received_at_ms < now - 660000)
        {
            self.history.pop_front();
        }
        self.invalid.retain(|&t, _| t >= start - 600000);
        if self.history.len() > 4096 {
            self.history.clear();
            self.invalid.insert(start, "RANGE_HISTORY_CAPACITY".into());
        }
    }
    pub fn phases(&self, start: i64, source_run: Option<&str>) -> Result<Vec<ReceivedRangeDepth>> {
        if let Some(reason) = self.invalid.get(&start) {
            anyhow::bail!("{reason}");
        }
        let mut phases = vec![];
        for off in [0, 120000, 180000] {
            phases.push(
                self.history
                    .iter()
                    .rev()
                    .find(|p| p.received_at_ms <= start + off)
                    .context("RANGE_DEPTH_MISSING_PHASE")?
                    .clone(),
            );
        }
        verify_producer(&phases, source_run)?;
        project_range_depth(&phases, start, "BTCUSDT", 60000)?;
        Ok(phases)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use trading_core::range_depth::{RangeDepthV1, SnapshotDepthCoverageV1};
    fn sample(t: i64, id: u64) -> ReceivedRangeDepth {
        ReceivedRangeDepth {
            received_at_ms: t,
            generated_at_ms: t - 1,
            source_schema: "liquidity_api_snapshot.v2".into(),
            symbol: "BTCUSDT".into(),
            source_run_id: Some("r".into()),
            run_id: "r".into(),
            config_hash: "c".into(),
            depth_sequence_continuous: true,
            depth_age_ms: Some(3),
            depth: Some(
                RangeDepthV1::from_book(
                    id,
                    t - 2,
                    t - 3,
                    Some(SnapshotDepthCoverageV1 {
                        snapshot_update_id: 1,
                        bid_floor_price: 98.,
                        ask_ceiling_price: 102.,
                    }),
                    [(99.99, 1.), (98., 2.)],
                    [(100.01, 1.), (102., 2.)],
                )
                .unwrap(),
            ),
        }
    }
    #[test]
    fn producer_identity_is_not_the_wall_engine_identity() {
        let rows = [600000, 720000, 780000]
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                let mut value = serde_json::to_value(sample(t, i as u64 + 2)).unwrap();
                value["run_id"] = json!("wall-v2-instance");
                value["source_run_id"] = json!("producer-run");
                serde_json::from_value(value).unwrap()
            })
            .collect();
        let mut history = RangeHistory::default();
        history.ingest(rows, false, false, 781000);
        assert_eq!(
            history.phases(600000, Some("producer-run")).unwrap().len(),
            3
        );
        assert!(history.phases(600000, Some("foreign-run")).is_err());
    }

    #[test]
    fn missing_producer_identity_cannot_be_inferred_from_equal_wall_name() {
        let rows = [600000, 720000, 780000]
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                let mut value = serde_json::to_value(sample(t, i as u64 + 2)).unwrap();
                value.as_object_mut().unwrap().remove("source_run_id");
                serde_json::from_value(value).unwrap()
            })
            .collect();
        let mut history = RangeHistory::default();
        history.ingest(rows, false, false, 781000);
        assert_eq!(
            history.phases(600000, Some("r")).unwrap_err().to_string(),
            "RANGE_SOURCE_IDENTITY_MISSING"
        );
    }

    #[test]
    fn producer_match_keeps_wall_generation_and_partial_depth_gates() {
        for (scenario, expected) in [
            ("wall_restart", "RANGE_DEPTH_SOURCE_CHANGED"),
            ("config_change", "RANGE_DEPTH_SOURCE_CHANGED"),
            ("partial", "RANGE_DEPTH_PARTIAL"),
            ("producer_restart", "RANGE_TRADE_SOURCE_MISMATCH"),
        ] {
            let mut rows = vec![sample(600000, 2), sample(720000, 3), sample(780000, 4)];
            match scenario {
                "wall_restart" => rows[1].run_id = "different-wall".into(),
                "config_change" => rows[1].config_hash = "different-config".into(),
                "partial" => {
                    rows[1].depth.as_mut().unwrap().bands[2]
                        .ask
                        .coverage_complete = false
                }
                _ => rows[1].source_run_id = Some("different-producer".into()),
            }
            let mut history = RangeHistory::default();
            history.ingest(rows, false, false, 781000);
            assert_eq!(
                history.phases(600000, Some("r")).unwrap_err().to_string(),
                expected
            );
        }
    }

    #[test]
    fn sourced_receipt_preserves_wall_id_and_unknown_legacy_identity() {
        let snapshot = crate::shock_candidate_oos::tests::wall_snapshot(599999);
        let legacy = ReceivedRangeDepth::from_snapshot(&snapshot, 600000);
        assert!(legacy.source_run_id.is_none());
        let received = ReceivedRangeDepth::from_sourced_snapshot(
            &trading_infra::liquidity_wall_v2_client::SourcedWallSnapshot {
                snapshot: snapshot.clone(),
                source_run_id: Some("producer".into()),
            },
            600000,
        );
        assert_eq!(received.run_id, snapshot.run_id);
        assert_eq!(received.source_run_id.as_deref(), Some("producer"));
        assert_eq!(received.received_at_ms, 600000);
    }

    #[test]
    fn history_selects_actual_receipts_and_keeps_failure_barriers() {
        let rows = vec![sample(600000, 2), sample(720000, 3), sample(780000, 4)];
        let mut h = RangeHistory::default();
        h.ingest(rows.clone(), false, false, 781000);
        assert_eq!(h.phases(600000, Some("r")).unwrap().len(), 3);
        assert!(h.phases(600000, Some("different-run")).is_err());
        h.ingest(vec![], true, false, 781100);
        assert!(h.phases(600000, Some("r")).is_err());
        let mut h = RangeHistory::default();
        let mut late = rows;
        late[1].received_at_ms += 1;
        h.ingest(late, false, false, 781000);
        assert!(h.phases(600000, Some("r")).is_err());
    }
    #[test]
    fn partial_snapshot_is_not_replaced_with_an_older_good_snapshot() {
        let mut rows = vec![
            sample(600000, 2),
            sample(720000, 3),
            sample(779900, 4),
            sample(780000, 5),
        ];
        rows[3].depth.as_mut().unwrap().bands[2]
            .bid
            .coverage_complete = false;
        let mut h = RangeHistory::default();
        h.ingest(rows, false, false, 781000);
        assert!(h
            .phases(600000, Some("r"))
            .unwrap_err()
            .to_string()
            .contains("PARTIAL"));
    }
    #[test]
    fn poll_failure_before_t0_cannot_reuse_pre_failure_depth() {
        let mut h = RangeHistory::default();
        h.ingest(vec![sample(599500, 2)], false, false, 599600);
        h.ingest(vec![], true, false, 599900);
        h.ingest(
            vec![sample(720000, 3), sample(780000, 4)],
            false,
            false,
            781000,
        );
        assert!(h.phases(600000, Some("r")).is_err());
    }
    #[test]
    fn poll_receipt_between_tick_and_drain_is_not_future_data() {
        let now = std::cell::Cell::new(780000);
        let mut h = RangeHistory::default();
        h.ingest_polled(
            || {
                now.set(780001);
                (
                    vec![
                        sample(600000, 2),
                        sample(720000, 3),
                        sample(780000, 4),
                        sample(780001, 5),
                    ],
                    false,
                    false,
                )
            },
            || now.get(),
        );
        // The newest observation is valid but remains excluded from the M3 cutoff.
        let phases = h.phases(600000, Some("r")).unwrap();
        assert_eq!(phases[2].received_at_ms, 780000);
        assert_eq!(h.history.back().unwrap().received_at_ms, 780001);
    }
    #[test]
    #[ignore = "local frozen artifacts; inference only"]
    fn dynamic_route_and_partial_fallback_preserve_exact_selected_model() {
        use super::super::bundle::freeze;
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
        let out = std::env::temp_dir().join(format!(
            "dynamic-route-{}-{}.json",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        freeze(
            &root.join("three_month_current_joint_20261002_v1/fold_06"),
            &root.join("historical_dynamic_enhancement_20261005_v2/fold_06/trade_range_depth.json"),
            &out,
            1791190000000,
        )
        .unwrap();
        let m = FrozenDynamic::load(&out).unwrap();
        let t = 1791190800000;
        let mut x = vec![0.; 103];
        x[0] = 0.6;
        x[35] = 0.9;
        let p:Prediction=serde_json::from_value(serde_json::json!({
            "schema_version":crate::fixed_joint_oos::PROTOCOL,"event_id":"dynamic-test",
            "window_start_ms":t,"target_settlement_ms":t+600000,"prediction_time_ms":t+181000,
            "model_sha256":m.identity,"build_sha":"b","session_id":"s","run_id":"run",
            "source_run_id":"r","strike_price":100.,"m0_volatility_bps":20.,"m0_available_at_ms":t+1000,
            "m0_source_tier":"fixture","phases":[],"p2":0.6,"p3":0.6,"path_features":vec![0.;9],
            "no_path_probability":null,"interactive_probability":0.6,"dynamic_inputs":x,
            "calibrated":false,"actionable":false
        })).unwrap();
        let phases = vec![sample(t, 2), sample(t + 120000, 3), sample(t + 180000, 4)];
        let row = prediction_row(&m, &p, Ok(phases.clone()), t + 181100).unwrap();
        assert_eq!(row["route"], "DYNAMIC_TRADE_RANGE_ENHANCEMENT");
        assert_eq!(row["dynamic_weight"], 1.0);
        let expected = m
            .model
            .predict_dynamic(
                &x,
                Some(&project_range_depth(&phases, t, "BTCUSDT", 60000).unwrap()),
                None,
            )
            .unwrap();
        assert_eq!(
            row["final"][0].as_f64().unwrap().to_bits(),
            expected.probability.to_bits()
        );
        let missing = prediction_row(
            &m,
            &p,
            Err(anyhow::anyhow!("RANGE_DEPTH_PARTIAL")),
            t + 181100,
        )
        .unwrap();
        assert_eq!(
            missing["final"][0].as_f64().unwrap().to_bits(),
            0.6f64.to_bits()
        );
        assert_eq!(missing["input_rejection"], "RANGE_DEPTH_PARTIAL");
        assert!(prediction_row(&m, &p, Ok(phases), t + 182001).is_err());
        std::fs::remove_file(out).unwrap();
    }
}
