//! Append-only eligibility decisions for Shock/FailedRetest research records.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};

use crate::failed_retest_oos::{
    FailedRetestCheckpointV1, FailedRetestEpisodeV1, FailedRetestEvidenceTierV1,
    FailedRetestRejectionV1, FailedRetestSettlementV1,
};

pub const QUALITY_DECISION_PROTOCOL: &str = "shock_oos_quality_decision.v1";
pub const TRAINING_SELECTION_PROTOCOL: &str = "shock_oos_training_selection.v1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SampleEligibility {
    QualifiedJoint,
    TradeBaselineOnly,
    Quarantined,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ShockOosQualityDecisionV1 {
    pub schema_version: String,
    pub decision_id: String,
    pub record_kind: String,
    pub record_id: String,
    pub observed_at_ms: i64,
    pub decided_at_ms: i64,
    pub eligibility: SampleEligibility,
    pub evidence_tier: String,
    pub blockers: Vec<String>,
    pub source_protocol: String,
    pub build_sha: String,
    pub actionable: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TrainingSelectionIdentityV1 {
    pub thresholds_sha256: String,
    pub source_candidate_sha256: String,
    pub build_sha: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrainingDisposition {
    SettledJoint,
    SettledTradeOnly,
    Unavailable,
    Pending,
    Quarantined,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TrainingSelectionRecordV1 {
    pub checkpoint_id: String,
    pub episode_id: String,
    pub disposition: TrainingDisposition,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct TrainingSelectionCountsV1 {
    pub total_checkpoints: usize,
    pub settled_joint: usize,
    pub settled_trade_only: usize,
    pub unavailable: usize,
    pub pending: usize,
    pub quarantined: usize,
    pub joint_episodes: usize,
    pub independent_ten_minute_joint_episodes: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ShockOosTrainingSelectionV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub identity: TrainingSelectionIdentityV1,
    pub counts: TrainingSelectionCountsV1,
    pub records: Vec<TrainingSelectionRecordV1>,
    pub joint_checkpoint_ids: Vec<String>,
    pub joint_episode_ids: Vec<String>,
    pub actionable: bool,
}

pub fn build_failed_retest_training_selection(
    identity: TrainingSelectionIdentityV1,
    generated_at_ms: i64,
    episodes: &[FailedRetestEpisodeV1],
    checkpoints: &[FailedRetestCheckpointV1],
    settlements: &[FailedRetestSettlementV1],
    rejections: &[FailedRetestRejectionV1],
    decisions: &[ShockOosQualityDecisionV1],
) -> anyhow::Result<ShockOosTrainingSelectionV1> {
    let mut checkpoint_index = BTreeMap::new();
    for checkpoint in checkpoints {
        ensure!(
            checkpoint_index
                .insert(checkpoint.checkpoint_id.as_str(), checkpoint)
                .is_none(),
            "DUPLICATE_TRAINING_CHECKPOINT_ID"
        );
    }
    let mut decision_index = BTreeMap::new();
    for decision in decisions {
        ensure!(
            decision.schema_version == QUALITY_DECISION_PROTOCOL,
            "QUALITY_DECISION_PROTOCOL_MISMATCH"
        );
        ensure!(
            decision_index
                .insert(decision.record_id.as_str(), decision)
                .is_none(),
            "DUPLICATE_TRAINING_QUALITY_RECORD_ID"
        );
    }
    let mut settlement_index = BTreeMap::new();
    for settlement in settlements {
        ensure!(
            checkpoint_index.contains_key(settlement.checkpoint_id.as_str()),
            "TRAINING_SETTLEMENT_UNKNOWN_CHECKPOINT"
        );
        ensure!(
            settlement_index
                .insert(settlement.checkpoint_id.as_str(), settlement)
                .is_none(),
            "DUPLICATE_TRAINING_SETTLEMENT_ID"
        );
    }

    let mut counts = TrainingSelectionCountsV1 {
        total_checkpoints: checkpoints.len(),
        ..TrainingSelectionCountsV1::default()
    };
    let mut records = Vec::with_capacity(checkpoints.len());
    let mut joint_checkpoint_ids = Vec::new();
    let mut joint_episode_ids = BTreeSet::new();

    for checkpoint in checkpoints {
        let decision = decision_index
            .get(checkpoint.checkpoint_id.as_str())
            .copied();
        let settlement = settlement_index
            .get(checkpoint.checkpoint_id.as_str())
            .copied();
        let unavailable_reason = unavailable_reason(checkpoint, rejections);
        let decision_conflict = decision.is_some_and(|decision| {
            decision.decision_id != format!("checkpoint:{}", checkpoint.checkpoint_id)
                || decision.record_kind != "FAILED_RETEST_CHECKPOINT"
                || decision.observed_at_ms != checkpoint.observed_at_ms
                || decision.source_protocol != checkpoint.schema_version
        });
        let settlement_conflict = settlement.is_some_and(|settlement| {
            settlement.episode_id != checkpoint.episode_id
                || settlement.checkpoint_state != checkpoint.state
                || settlement.observed_at_ms != checkpoint.observed_at_ms
        });
        let (disposition, reason) = if decision.is_none() {
            (
                TrainingDisposition::Quarantined,
                Some("QUALITY_DECISION_MISSING".to_string()),
            )
        } else if decision_conflict {
            (
                TrainingDisposition::Quarantined,
                Some("QUALITY_DECISION_CONFLICT".to_string()),
            )
        } else if settlement_conflict || (settlement.is_some() && unavailable_reason.is_some()) {
            (
                TrainingDisposition::Quarantined,
                Some("SETTLEMENT_DISPOSITION_CONFLICT".to_string()),
            )
        } else if decision
            .is_some_and(|decision| decision.eligibility == SampleEligibility::Quarantined)
        {
            (
                TrainingDisposition::Quarantined,
                Some("QUALITY_DECISION_QUARANTINED".to_string()),
            )
        } else if settlement.is_some() {
            match decision.map(|decision| decision.eligibility) {
                Some(SampleEligibility::QualifiedJoint) => {
                    joint_checkpoint_ids.push(checkpoint.checkpoint_id.clone());
                    joint_episode_ids.insert(checkpoint.episode_id.clone());
                    (TrainingDisposition::SettledJoint, None)
                }
                Some(SampleEligibility::TradeBaselineOnly) => {
                    (TrainingDisposition::SettledTradeOnly, None)
                }
                Some(SampleEligibility::Quarantined) | None => unreachable!(),
            }
        } else if let Some(reason) = unavailable_reason {
            (TrainingDisposition::Unavailable, Some(reason.to_string()))
        } else {
            (TrainingDisposition::Pending, None)
        };
        match disposition {
            TrainingDisposition::SettledJoint => counts.settled_joint += 1,
            TrainingDisposition::SettledTradeOnly => counts.settled_trade_only += 1,
            TrainingDisposition::Unavailable => counts.unavailable += 1,
            TrainingDisposition::Pending => counts.pending += 1,
            TrainingDisposition::Quarantined => counts.quarantined += 1,
        }
        records.push(TrainingSelectionRecordV1 {
            checkpoint_id: checkpoint.checkpoint_id.clone(),
            episode_id: checkpoint.episode_id.clone(),
            disposition,
            reason,
        });
    }

    counts.joint_episodes = joint_episode_ids.len();
    counts.independent_ten_minute_joint_episodes =
        independent_joint_episode_count(episodes, &joint_episode_ids);
    ensure!(
        counts.settled_joint
            + counts.settled_trade_only
            + counts.unavailable
            + counts.pending
            + counts.quarantined
            == counts.total_checkpoints,
        "TRAINING_SELECTION_COUNTS_DO_NOT_RECONCILE"
    );
    joint_checkpoint_ids.sort();
    let joint_episode_ids = joint_episode_ids.into_iter().collect();
    Ok(ShockOosTrainingSelectionV1 {
        schema_version: TRAINING_SELECTION_PROTOCOL.into(),
        generated_at_ms,
        identity,
        counts,
        records,
        joint_checkpoint_ids,
        joint_episode_ids,
        actionable: false,
    })
}

fn unavailable_reason<'a>(
    checkpoint: &FailedRetestCheckpointV1,
    rejections: &'a [FailedRetestRejectionV1],
) -> Option<&'a str> {
    rejections.iter().find_map(|rejection| {
        let checkpoint_specific_supervisor_interruption = rejection.reason
            == "SUPERVISOR_QUALITY_INTERRUPTED"
            && rejection.rejection_id
                == format!(
                    "{}:SUPERVISOR_QUALITY_INTERRUPTED",
                    checkpoint.checkpoint_id
                );
        let settlement_unavailable = matches!(
            rejection.reason.as_str(),
            "SETTLEMENT_DEADLINE_MISSED"
                | "SETTLEMENT_SOURCE_RANGE_ENDED"
                | "AGGTRADE_TRANSPORT_DISCONTINUITY"
                | "SOURCE_RUN_CHANGED"
                | "TRADE_CONTINUITY_REJECTED"
        ) && rejection.episode_id.as_deref()
            == Some(checkpoint.episode_id.as_str())
            && rejection.last_state == Some(checkpoint.state)
            && rejection
                .rejection_id
                .starts_with(&format!("{}:", checkpoint.checkpoint_id));
        (checkpoint_specific_supervisor_interruption || settlement_unavailable)
            .then_some(rejection.reason.as_str())
    })
}

fn independent_joint_episode_count(
    episodes: &[FailedRetestEpisodeV1],
    joint_episode_ids: &BTreeSet<String>,
) -> usize {
    let mut cutoffs = episodes
        .iter()
        .filter(|episode| joint_episode_ids.contains(&episode.identity.episode_id))
        .map(|episode| episode.identity.source_cutoff_ms)
        .collect::<Vec<_>>();
    cutoffs.sort_unstable();
    let mut last_admitted = None;
    let mut count = 0;
    for cutoff in cutoffs {
        if last_admitted.is_none_or(|last| cutoff.saturating_sub(last) >= 600_000) {
            last_admitted = Some(cutoff);
            count += 1;
        }
    }
    count
}

pub fn classify_failed_retest_checkpoint(
    checkpoint: &FailedRetestCheckpointV1,
    build_sha: &str,
    decided_at_ms: i64,
) -> ShockOosQualityDecisionV1 {
    let mut blockers = checkpoint.quality_reasons.clone();
    blockers.sort();
    blockers.dedup();
    let eligibility = match checkpoint.evidence_tier {
        FailedRetestEvidenceTierV1::DynamicWall if blockers.is_empty() => {
            SampleEligibility::QualifiedJoint
        }
        FailedRetestEvidenceTierV1::TradeOnly => {
            if blockers.iter().all(|reason| {
                reason == "DYNAMIC_WALL_UNAVAILABLE_AT_SEED" || reason == "DYNAMIC_WALL_UNAVAILABLE"
            }) {
                SampleEligibility::TradeBaselineOnly
            } else {
                SampleEligibility::Quarantined
            }
        }
        FailedRetestEvidenceTierV1::DynamicWall => SampleEligibility::Quarantined,
    };
    ShockOosQualityDecisionV1 {
        schema_version: QUALITY_DECISION_PROTOCOL.into(),
        decision_id: format!("checkpoint:{}", checkpoint.checkpoint_id),
        record_kind: "FAILED_RETEST_CHECKPOINT".into(),
        record_id: checkpoint.checkpoint_id.clone(),
        observed_at_ms: checkpoint.observed_at_ms,
        decided_at_ms,
        eligibility,
        evidence_tier: match checkpoint.evidence_tier {
            FailedRetestEvidenceTierV1::TradeOnly => "TRADE_ONLY",
            FailedRetestEvidenceTierV1::DynamicWall => "DYNAMIC_WALL",
        }
        .into(),
        blockers,
        source_protocol: checkpoint.schema_version.clone(),
        build_sha: build_sha.into(),
        actionable: false,
    }
}

#[derive(Debug)]
pub struct ShockOosQualityLedger {
    path: PathBuf,
    decisions: BTreeMap<String, ShockOosQualityDecisionV1>,
}

impl ShockOosQualityLedger {
    pub fn open(output_dir: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(output_dir)?;
        let path = output_dir.join("quality_decisions.jsonl");
        let mut decisions = BTreeMap::new();
        match fs::File::open(&path) {
            Ok(file) => {
                for (index, line) in BufReader::new(file).lines().enumerate() {
                    let line = line.with_context(|| format!("read {}", path.display()))?;
                    if line.trim().is_empty() {
                        continue;
                    }
                    let decision: ShockOosQualityDecisionV1 = serde_json::from_str(&line)
                        .with_context(|| format!("parse {} line {}", path.display(), index + 1))?;
                    ensure!(
                        decision.schema_version == QUALITY_DECISION_PROTOCOL,
                        "QUALITY_DECISION_PROTOCOL_MISMATCH"
                    );
                    ensure!(
                        decisions
                            .insert(decision.decision_id.clone(), decision)
                            .is_none(),
                        "DUPLICATE_QUALITY_DECISION_ID"
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
        }
        Ok(Self { path, decisions })
    }

    pub fn append_if_absent(
        &mut self,
        decision: &ShockOosQualityDecisionV1,
    ) -> anyhow::Result<bool> {
        ensure!(
            decision.schema_version == QUALITY_DECISION_PROTOCOL,
            "QUALITY_DECISION_PROTOCOL_MISMATCH"
        );
        if let Some(existing) = self.decisions.get(&decision.decision_id) {
            ensure!(existing == decision, "QUALITY_DECISION_CHANGED");
            return Ok(false);
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("open {}", self.path.display()))?;
        serde_json::to_writer(&mut file, decision)?;
        file.write_all(b"\n")?;
        file.sync_data()?;
        self.decisions
            .insert(decision.decision_id.clone(), decision.clone());
        Ok(true)
    }

    pub fn counts(&self) -> QualityCounts {
        let mut counts = QualityCounts::default();
        for decision in self.decisions.values() {
            match decision.eligibility {
                SampleEligibility::QualifiedJoint => counts.qualified_joint += 1,
                SampleEligibility::TradeBaselineOnly => counts.trade_baseline_only += 1,
                SampleEligibility::Quarantined => counts.quarantined += 1,
            }
        }
        counts
    }

    pub fn decisions(&self) -> Vec<ShockOosQualityDecisionV1> {
        self.decisions.values().cloned().collect()
    }

    pub fn eligibility_for_record(&self, record_id: &str) -> Option<SampleEligibility> {
        self.decisions
            .get(&format!("checkpoint:{record_id}"))
            .map(|decision| decision.eligibility)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct QualityCounts {
    pub qualified_joint: usize,
    pub trade_baseline_only: usize,
    pub quarantined: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failed_retest_oos::{
        AttackWaveFactsV1, FailedRetestRejectionV1, FailedRetestSettlementV1, FailedRetestStateV1,
        FailedRetestTransitionFactsV1, RecoveryDirection, SettlementDirectionV1,
    };

    fn transition() -> FailedRetestTransitionFactsV1 {
        let attack = AttackWaveFactsV1 {
            started_at_ms: 1,
            ended_at_ms: 2,
            first_trade_id: 1,
            last_trade_id: 2,
            trade_count: 2,
            aggressive_quote: 100.0,
            aligned_displacement_bps: 1.0,
            path_length_bps: 1.0,
            extreme_price: 100.0,
        };
        FailedRetestTransitionFactsV1 {
            cutoff_ms: 10_000,
            latest_event_ms: 10_000,
            reference_price: 100.0,
            source_frontier_trade_id: 7,
            source_fresh: true,
            trade_frontier_complete: true,
            initial_attack: attack,
            continuing_pressure_quote: 1.0,
            continuing_aligned_displacement_bps: 1.0,
            reclaim_bps: 1.0,
            second_attack: None,
            extreme_penetration_bps: 0.0,
            outside_extreme_duration_ms: 0,
            outside_extreme_quote: 0.0,
            post_retest_reclaim_bps: 1.0,
            wall: None,
        }
    }

    fn checkpoint(
        tier: FailedRetestEvidenceTierV1,
        reasons: Vec<String>,
    ) -> FailedRetestCheckpointV1 {
        FailedRetestCheckpointV1 {
            schema_version: "failed_retest_checkpoint.v1".into(),
            checkpoint_id: "episode:FAILED_RETEST".into(),
            episode_id: "episode".into(),
            state: FailedRetestStateV1::FailedRetest,
            recovery_direction: RecoveryDirection::Up,
            observed_at_ms: 10_000,
            reference_price: 100.0,
            state_age_ms: 1_000,
            source_frontier_trade_id: 7,
            evidence_tier: tier,
            transition_facts: transition(),
            dynamic_wall: None,
            quality_reasons: reasons,
            actionable: false,
        }
    }

    fn named_checkpoint(
        checkpoint_id: &str,
        episode_id: &str,
        tier: FailedRetestEvidenceTierV1,
        reasons: Vec<String>,
    ) -> FailedRetestCheckpointV1 {
        let mut checkpoint = checkpoint(tier, reasons);
        checkpoint.checkpoint_id = checkpoint_id.into();
        checkpoint.episode_id = episode_id.into();
        checkpoint
    }

    fn settlement(checkpoint: &FailedRetestCheckpointV1) -> FailedRetestSettlementV1 {
        FailedRetestSettlementV1 {
            schema_version: "failed_retest_settlement.v1".into(),
            checkpoint_id: checkpoint.checkpoint_id.clone(),
            episode_id: checkpoint.episode_id.clone(),
            checkpoint_state: checkpoint.state,
            observed_at_ms: checkpoint.observed_at_ms,
            target_ms: checkpoint.observed_at_ms + 600_000,
            recorded_at_ms: checkpoint.observed_at_ms + 600_001,
            recovery_direction: checkpoint.recovery_direction,
            terminal_direction: SettlementDirectionV1::Up,
            terminal_trade_id: 8,
            terminal_price: 101.0,
            terminal_return_bps: 100.0,
            aligned_terminal_return_bps: 100.0,
            recovery_correct: true,
            mfe_bps: 100.0,
            mfe_at_ms: checkpoint.observed_at_ms + 1,
            mae_bps: 0.0,
            mae_at_ms: checkpoint.observed_at_ms,
            actionable: false,
        }
    }

    fn rejection(checkpoint: &FailedRetestCheckpointV1, reason: &str) -> FailedRetestRejectionV1 {
        FailedRetestRejectionV1 {
            rejection_id: if reason == "SUPERVISOR_QUALITY_INTERRUPTED" {
                format!("{}:{reason}", checkpoint.checkpoint_id)
            } else {
                format!("{}:{}:{reason}", checkpoint.checkpoint_id, 610_000)
            },
            episode_id: Some(checkpoint.episode_id.clone()),
            recorded_at_ms: 610_000,
            last_state: Some(checkpoint.state),
            reason: reason.into(),
            actionable: false,
        }
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "shock-oos-quality-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    #[test]
    fn classifies_joint_baseline_and_quarantine_without_forcing_wall_usefulness() {
        let joint = classify_failed_retest_checkpoint(
            &checkpoint(FailedRetestEvidenceTierV1::DynamicWall, vec![]),
            "build",
            11_000,
        );
        assert_eq!(joint.eligibility, SampleEligibility::QualifiedJoint);

        let baseline = classify_failed_retest_checkpoint(
            &checkpoint(
                FailedRetestEvidenceTierV1::TradeOnly,
                vec!["DYNAMIC_WALL_UNAVAILABLE".into()],
            ),
            "build",
            11_000,
        );
        assert_eq!(baseline.eligibility, SampleEligibility::TradeBaselineOnly);

        let quarantined = classify_failed_retest_checkpoint(
            &checkpoint(
                FailedRetestEvidenceTierV1::DynamicWall,
                vec!["DEPTH_SEQUENCE_GAP".into()],
            ),
            "build",
            11_000,
        );
        assert_eq!(quarantined.eligibility, SampleEligibility::Quarantined);
    }

    #[test]
    fn append_is_idempotent_and_never_rewrites_source_evidence() {
        let root = temp_dir();
        fs::create_dir_all(&root).unwrap();
        let source = root.join("checkpoints.jsonl");
        fs::write(&source, b"source-evidence\n").unwrap();
        let before = fs::read(&source).unwrap();
        let decision = classify_failed_retest_checkpoint(
            &checkpoint(FailedRetestEvidenceTierV1::DynamicWall, vec![]),
            "build",
            11_000,
        );
        let mut ledger = ShockOosQualityLedger::open(&root).unwrap();
        assert!(ledger.append_if_absent(&decision).unwrap());
        assert!(!ledger.append_if_absent(&decision).unwrap());
        assert_eq!(ledger.counts().qualified_joint, 1);
        assert_eq!(ledger.decisions(), vec![decision]);
        assert_eq!(fs::read(source).unwrap(), before);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn training_selection_classifies_every_checkpoint_once() {
        let joint = named_checkpoint(
            "joint:FAILED_RETEST",
            "joint",
            FailedRetestEvidenceTierV1::DynamicWall,
            vec![],
        );
        let trade_only = named_checkpoint(
            "trade:FAILED_RETEST",
            "trade",
            FailedRetestEvidenceTierV1::TradeOnly,
            vec![],
        );
        let deadline = named_checkpoint(
            "deadline:FAILED_RETEST",
            "deadline",
            FailedRetestEvidenceTierV1::DynamicWall,
            vec![],
        );
        let interrupted = named_checkpoint(
            "interrupted:FAILED_RETEST",
            "interrupted",
            FailedRetestEvidenceTierV1::DynamicWall,
            vec![],
        );
        let pending = named_checkpoint(
            "pending:FAILED_RETEST",
            "pending",
            FailedRetestEvidenceTierV1::DynamicWall,
            vec![],
        );
        let quarantined = named_checkpoint(
            "quarantined:FAILED_RETEST",
            "quarantined",
            FailedRetestEvidenceTierV1::DynamicWall,
            vec!["DEPTH_SEQUENCE_GAP".into()],
        );
        let checkpoints = vec![
            joint.clone(),
            trade_only.clone(),
            deadline.clone(),
            interrupted.clone(),
            pending.clone(),
            quarantined.clone(),
        ];
        let decisions = checkpoints
            .iter()
            .map(|checkpoint| classify_failed_retest_checkpoint(checkpoint, "build", 11_000))
            .collect::<Vec<_>>();
        let selection = build_failed_retest_training_selection(
            TrainingSelectionIdentityV1 {
                thresholds_sha256: "thresholds".into(),
                source_candidate_sha256: "candidate".into(),
                build_sha: "build".into(),
            },
            20_000,
            &[],
            &checkpoints,
            &[settlement(&joint), settlement(&trade_only)],
            &[
                rejection(&deadline, "SETTLEMENT_DEADLINE_MISSED"),
                rejection(&interrupted, "SUPERVISOR_QUALITY_INTERRUPTED"),
            ],
            &decisions,
        )
        .unwrap();

        assert_eq!(selection.counts.total_checkpoints, 6);
        assert_eq!(selection.counts.settled_joint, 1);
        assert_eq!(selection.counts.settled_trade_only, 1);
        assert_eq!(selection.counts.unavailable, 2);
        assert_eq!(selection.counts.pending, 1);
        assert_eq!(selection.counts.quarantined, 1);
        assert_eq!(selection.joint_checkpoint_ids, vec![joint.checkpoint_id]);
        assert_eq!(
            selection
                .records
                .iter()
                .find(|record| record.checkpoint_id == interrupted.checkpoint_id)
                .unwrap()
                .disposition,
            TrainingDisposition::Unavailable
        );
    }

    #[test]
    fn training_selection_marks_trade_path_interruptions_unavailable() {
        for reason in [
            "AGGTRADE_TRANSPORT_DISCONTINUITY",
            "SOURCE_RUN_CHANGED",
            "TRADE_CONTINUITY_REJECTED",
        ] {
            let checkpoint = named_checkpoint(
                "interrupted:FAILED_RETEST",
                "interrupted",
                FailedRetestEvidenceTierV1::DynamicWall,
                vec![],
            );
            let decision = classify_failed_retest_checkpoint(&checkpoint, "build", 11_000);
            let selection = build_failed_retest_training_selection(
                TrainingSelectionIdentityV1 {
                    thresholds_sha256: "thresholds".into(),
                    source_candidate_sha256: "candidate".into(),
                    build_sha: "build".into(),
                },
                20_000,
                &[],
                std::slice::from_ref(&checkpoint),
                &[],
                &[rejection(&checkpoint, reason)],
                &[decision],
            )
            .unwrap();

            assert_eq!(selection.counts.unavailable, 1, "{reason}");
            assert_eq!(selection.counts.pending, 0, "{reason}");
            assert_eq!(
                selection.records[0].disposition,
                TrainingDisposition::Unavailable,
                "{reason}"
            );
            assert_eq!(selection.records[0].reason.as_deref(), Some(reason));
        }
    }
}
