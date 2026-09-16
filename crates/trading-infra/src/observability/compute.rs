use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ComputeStatus {
    Completed,
    Rejected,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputeTerminal {
    pub status: ComputeStatus,
    pub latency_ms: u64,
}

#[derive(Debug)]
struct ComputeLifecycleState {
    started_ms: u64,
    terminal: bool,
}

impl ComputeLifecycleState {
    fn new(started_ms: u64) -> Self {
        Self {
            started_ms,
            terminal: false,
        }
    }

    fn complete(&mut self, ended_ms: u64) -> Option<ComputeTerminal> {
        self.finish(ComputeStatus::Completed, ended_ms)
    }

    fn reject(&mut self, ended_ms: u64) -> Option<ComputeTerminal> {
        self.finish(ComputeStatus::Rejected, ended_ms)
    }

    fn fail(&mut self, ended_ms: u64) -> Option<ComputeTerminal> {
        self.finish(ComputeStatus::Failed, ended_ms)
    }

    fn cancel(&mut self, ended_ms: u64) -> Option<ComputeTerminal> {
        self.finish(ComputeStatus::Cancelled, ended_ms)
    }

    fn finish(&mut self, status: ComputeStatus, ended_ms: u64) -> Option<ComputeTerminal> {
        if self.terminal {
            return None;
        }
        self.terminal = true;
        Some(ComputeTerminal {
            status,
            latency_ms: ended_ms.saturating_sub(self.started_ms),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_observability_complete_records_latency_once() {
        let mut state = ComputeLifecycleState::new(1_000);

        let completed = state.complete(1_037).expect("first outcome");

        assert_eq!(completed.status, ComputeStatus::Completed);
        assert_eq!(completed.latency_ms, 37);
        assert!(state.reject(1_040).is_none());
        assert!(state.fail(1_050).is_none());
        assert!(state.cancel(1_060).is_none());
    }

    #[test]
    fn compute_observability_supports_every_terminal_outcome() {
        let mut rejected = ComputeLifecycleState::new(2_000);
        let mut failed = ComputeLifecycleState::new(2_000);
        let mut cancelled = ComputeLifecycleState::new(2_000);

        assert_eq!(
            rejected.reject(2_015).expect("rejected").status,
            ComputeStatus::Rejected
        );
        assert_eq!(
            failed.fail(2_020).expect("failed").status,
            ComputeStatus::Failed
        );
        assert_eq!(
            cancelled.cancel(2_025).expect("cancelled").status,
            ComputeStatus::Cancelled
        );
    }

    #[test]
    fn compute_observability_saturates_backwards_clock_delta() {
        let mut state = ComputeLifecycleState::new(3_000);

        assert_eq!(state.complete(2_999).expect("completed").latency_ms, 0);
    }
}
