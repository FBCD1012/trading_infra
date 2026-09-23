//! Append-only eligibility decisions for Shock/FailedRetest research records.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::failed_retest_oos::{FailedRetestCheckpointV1, FailedRetestEvidenceTierV1};

pub const QUALITY_DECISION_PROTOCOL: &str = "shock_oos_quality_decision.v1";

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
        AttackWaveFactsV1, FailedRetestStateV1, FailedRetestTransitionFactsV1, RecoveryDirection,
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
        assert_eq!(fs::read(source).unwrap(), before);
        fs::remove_dir_all(root).ok();
    }
}
