//! Shared source-readiness classification and its retained diagnostic evidence.
//! Diagnostic counters do not participate in model features.
use super::*;

pub(super) fn trade_input_mode(
    s: &trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2,
    received: i64,
) -> &'static str {
    match s.agg_trade_age_ms {
        Some(age) if (0..=MAX_GAP).contains(&age) => "FRESH_TRADE",
        Some(age)
            if age > MAX_GAP
                && s.trade_input.as_ref().is_some_and(|e| {
                    e.transport.observed_at_ms <= s.generated_at.timestamp_millis()
                        && s.generated_at.timestamp_millis() <= received
                        && e.locally_caught_up_at(received)
                }) =>
        {
            "LOCALLY_CAUGHT_UP_QUIET"
        }
        _ => "UNCONFIRMED",
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessSourceEvidence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_input: Option<trading_core::liquidity_wall_v2::WallTradeInputV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_input_mode: Option<String>,
    pub warmed_up: bool,
    pub depth_sequence_continuous: bool,
    pub depth_age_ms: Option<i64>,
    pub agg_trade_age_ms: Option<i64>,
    pub book_ticker_age_ms: Option<i64>,
    pub depth_received_at_ms: Option<i64>,
    pub depth_exchange_event_at_ms: Option<i64>,
    pub adaptive_rejection: Option<String>,
    pub reasons: Vec<String>,
}

impl ProcessSourceEvidence {
    pub(super) fn capture(
        s: &SourcedWallSnapshot,
        received: i64,
        adaptive_rejection: Option<String>,
    ) -> Self {
        let s = &s.snapshot;
        let trade_mode = trade_input_mode(s, received);
        let mut reasons = Vec::new();
        if !s.warmed_up {
            reasons.push("WALL_NOT_WARMED_UP".into());
        }
        if !s.depth_sequence_continuous {
            reasons.push("DEPTH_SEQUENCE_GAP".into());
        }
        for (name, age) in [
            ("DEPTH", s.depth_age_ms),
            ("AGG_TRADE", s.agg_trade_age_ms),
            ("BOOK_TICKER", s.book_ticker_age_ms),
        ] {
            if name == "AGG_TRADE" && trade_mode == "LOCALLY_CAUGHT_UP_QUIET" {
                continue;
            }
            let suffix = match age {
                None => Some("MISSING"),
                Some(t) if t < 0 => Some("NEGATIVE_AGE"),
                Some(t) if t > MAX_GAP => Some("STALE"),
                _ => None,
            };
            if let Some(suffix) = suffix {
                reasons.push(format!("{name}_{suffix}"));
            }
        }
        Self {
            trade_input: s.trade_input.clone(),
            trade_input_mode: Some(trade_mode.into()),
            warmed_up: s.warmed_up,
            depth_sequence_continuous: s.depth_sequence_continuous,
            depth_age_ms: s.depth_age_ms,
            agg_trade_age_ms: s.agg_trade_age_ms,
            book_ticker_age_ms: s.book_ticker_age_ms,
            depth_received_at_ms: s.adaptive_depth.as_ref().map(|d| d.received_at_ms),
            depth_exchange_event_at_ms: s.adaptive_depth.as_ref().map(|d| d.exchange_event_at_ms),
            adaptive_rejection,
            reasons,
        }
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.trade_input_mode.as_ref().map_or(0, String::capacity)
            + self.trade_input.as_ref().map_or(0, |e| {
                e.schema_version.capacity()
                    + e.transport.schema_version.capacity()
                    + e.transport
                        .ingestion
                        .as_ref()
                        .map_or(0, |i| i.schema_version.capacity())
            })
            + self.reasons.capacity() * std::mem::size_of::<String>()
            + self.reasons.iter().map(String::capacity).sum::<usize>()
            + self.adaptive_rejection.as_ref().map_or(0, String::capacity)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectedSourceFrame {
    pub received_at_ms: i64,
    pub generated_at_ms: i64,
    pub rejection: Option<String>,
    pub source_evidence: ProcessSourceEvidence,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessSourceDiagnostics {
    pub sampled_frames: usize,
    pub frames_without_diagnostics: usize,
    pub sampled_reason_counts: BTreeMap<String, usize>,
    pub first_rejected_frame: Option<RejectedSourceFrame>,
}

impl ProcessSourceDiagnostics {
    pub(super) fn observe(&mut self, frame: &ProcessFrame) {
        self.sampled_frames += 1;
        let Some(evidence) = &frame.source_evidence else {
            self.frames_without_diagnostics += 1;
            return;
        };
        for reason in evidence
            .reasons
            .iter()
            .chain(evidence.adaptive_rejection.iter())
        {
            *self
                .sampled_reason_counts
                .entry(reason.clone())
                .or_default() += 1;
        }
        if frame.rejection.is_some() && self.first_rejected_frame.is_none() {
            self.first_rejected_frame = Some(RejectedSourceFrame {
                received_at_ms: frame.received_at_ms,
                generated_at_ms: frame.generated_at_ms,
                rejection: frame.rejection.clone(),
                source_evidence: evidence.clone(),
            });
        }
    }

    pub(super) fn summary(&self) -> String {
        let reasons = self
            .sampled_reason_counts
            .iter()
            .take(2)
            .map(|(reason, count)| format!("{reason}×{count}"))
            .collect::<Vec<_>>()
            .join(",");
        if reasons.is_empty() {
            if self.frames_without_diagnostics > 0 {
                "来源细项未留档".into()
            } else {
                String::new()
            }
        } else {
            let more = self.sampled_reason_counts.len().saturating_sub(2);
            if more > 0 {
                format!("来源采样 {reasons}(+{more}项)")
            } else {
                format!("来源采样 {reasons}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_pair_failure_never_inherits_an_older_source_failure() {
        let root = std::env::temp_dir().join(format!(
            "source-diagnostics-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let mut store = ProcessStore::open(&root, 599999, 0).unwrap();
        store.progress.latest_source_diagnostics = Some(ProcessSourceDiagnostics::default());
        store.count_pair(
            600000,
            &json!({"eligible":false,"rejection":"PROCESS_PAIR_SOURCE_MISMATCH"}),
        );
        assert!(
            store.progress.latest_source_diagnostics.is_none(),
            "source evidence must belong to the reported rejection"
        );
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
}
