use std::{collections::BTreeMap, sync::Arc, time::Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    HealthState, ModuleContext, ModuleDescriptor, ModuleKind, ObservabilityLayer, ProcessIdentity,
    new_id,
};

const MAX_INPUTS: usize = 32;
const MAX_METADATA_TEXT: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComputeInput {
    pub source: String,
    pub age_ms: Option<u64>,
    pub complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence_id: Option<String>,
}

impl ComputeInput {
    pub fn fresh(source: impl Into<String>, age_ms: u64) -> Self {
        Self {
            source: bounded(source),
            age_ms: Some(age_ms),
            complete: true,
            quality: Some("fresh".to_owned()),
            sequence_id: None,
        }
    }

    pub fn unavailable(source: impl Into<String>) -> Self {
        Self {
            source: bounded(source),
            age_ms: None,
            complete: false,
            quality: Some("unavailable".to_owned()),
            sequence_id: None,
        }
    }

    pub fn with_complete(mut self, complete: bool) -> Self {
        self.complete = complete;
        self
    }

    pub fn with_quality(mut self, quality: impl Into<String>) -> Self {
        self.quality = Some(bounded(quality));
        self
    }

    pub fn with_sequence_id(mut self, sequence_id: impl Into<String>) -> Self {
        self.sequence_id = Some(bounded(sequence_id));
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComputeOutput {
    pub protocol: String,
    pub event_id: Option<String>,
    pub quality: BTreeMap<String, Value>,
}

impl ComputeOutput {
    pub fn new(protocol: impl Into<String>) -> Self {
        Self {
            protocol: bounded(protocol),
            event_id: None,
            quality: BTreeMap::new(),
        }
    }

    pub fn with_event_id(mut self, event_id: impl Into<String>) -> Self {
        self.event_id = Some(bounded(event_id));
        self
    }

    pub fn with_quality(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        if self.quality.len() < MAX_INPUTS {
            self.quality.insert(bounded(key), value.into());
        }
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ComputeOperation {
    phase: String,
    symbol: Option<String>,
    window_id: Option<String>,
    event_id: Option<String>,
    dataset_id: Option<String>,
    model_id: Option<String>,
    protocol_version: Option<String>,
    build_sha: Option<String>,
    inputs: Vec<ComputeInput>,
}

impl ComputeOperation {
    pub fn new(phase: impl Into<String>) -> Self {
        Self {
            phase: bounded(phase),
            symbol: None,
            window_id: None,
            event_id: None,
            dataset_id: None,
            model_id: None,
            protocol_version: None,
            build_sha: None,
            inputs: Vec::new(),
        }
    }

    pub fn with_symbol(mut self, value: impl Into<String>) -> Self {
        self.symbol = Some(bounded(value));
        self
    }

    pub fn with_window_id(mut self, value: impl Into<String>) -> Self {
        self.window_id = Some(bounded(value));
        self
    }

    pub fn with_event_id(mut self, value: impl Into<String>) -> Self {
        self.event_id = Some(bounded(value));
        self
    }

    pub fn with_dataset_id(mut self, value: impl Into<String>) -> Self {
        self.dataset_id = Some(bounded(value));
        self
    }

    pub fn with_model_id(mut self, value: impl Into<String>) -> Self {
        self.model_id = Some(bounded(value));
        self
    }

    pub fn with_protocol_version(mut self, value: impl Into<String>) -> Self {
        self.protocol_version = Some(bounded(value));
        self
    }

    pub fn with_build_sha(mut self, value: impl Into<String>) -> Self {
        self.build_sha = Some(bounded(value));
        self
    }

    pub fn with_input(mut self, input: ComputeInput) -> Self {
        if self.inputs.len() < MAX_INPUTS {
            self.inputs.push(input);
        }
        self
    }
}

trait ComputeClock: Send + Sync + std::fmt::Debug {
    fn now_ms(&self) -> u64;
}

#[derive(Debug)]
struct MonotonicClock {
    origin: Instant,
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl ComputeClock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        self.origin.elapsed().as_millis().min(u64::MAX as u128) as u64
    }
}

#[derive(Debug, Clone)]
pub struct ComputeObserver {
    inner: Arc<ComputeObserverInner>,
}

#[derive(Debug)]
struct ComputeObserverInner {
    context: ModuleContext,
    clock: Arc<dyn ComputeClock>,
}

impl ComputeObserver {
    pub fn new(
        identity: ProcessIdentity,
        module: impl Into<String>,
        version: impl Into<String>,
    ) -> Self {
        let context = ModuleContext::new(
            identity,
            ModuleDescriptor::new(
                module,
                ObservabilityLayer::Compute,
                version,
                ModuleKind::Calculator,
            ),
        );
        context.registered();
        context.started();
        context.health(HealthState::Healthy, "compute observer ready");
        Self {
            inner: Arc::new(ComputeObserverInner {
                context,
                clock: Arc::new(MonotonicClock::default()),
            }),
        }
    }

    pub fn begin(&self, operation: ComputeOperation) -> ComputeGuard {
        let operation_id = new_id("compute");
        let context = operation.context(self.inner.context.clone());
        let mut event = context.event(
            tracing::Level::DEBUG,
            "compute.started",
            "calculation started",
        );
        add_common_fields(&mut event.fields, &operation_id, &operation);
        context.emit(event);
        ComputeGuard {
            context,
            operation,
            operation_id,
            lifecycle: ComputeLifecycleState::new(self.inner.clock.now_ms()),
            observer: Arc::clone(&self.inner),
        }
    }
}

impl Drop for ComputeObserverInner {
    fn drop(&mut self) {
        self.context.stopped();
    }
}

#[derive(Debug)]
pub struct ComputeGuard {
    context: ModuleContext,
    operation: ComputeOperation,
    operation_id: String,
    lifecycle: ComputeLifecycleState,
    observer: Arc<ComputeObserverInner>,
}

impl ComputeGuard {
    pub fn complete(mut self, output: ComputeOutput) {
        let now_ms = self.observer.clock.now_ms();
        if let Some(terminal) = self.lifecycle.complete(now_ms) {
            let mut context = self.context.clone();
            if let Some(event_id) = output.event_id.as_ref() {
                context = context.with_event_id(event_id);
            }
            context = context.with_protocol_version(&output.protocol);
            let mut event = context.event(
                tracing::Level::DEBUG,
                "compute.completed",
                "calculation completed",
            );
            add_terminal_fields(
                &mut event.fields,
                &self.operation_id,
                &self.operation,
                terminal,
            );
            event.fields.insert(
                "quality".to_owned(),
                serde_json::to_value(output.quality).unwrap_or(Value::Null),
            );
            context.emit(event);
        }
    }

    pub fn reject(mut self, reason_code: impl Into<String>, message: impl Into<String>) {
        let now_ms = self.observer.clock.now_ms();
        if let Some(terminal) = self.lifecycle.reject(now_ms) {
            let mut event =
                self.context
                    .event(tracing::Level::WARN, "compute.rejected", bounded(message));
            add_terminal_fields(
                &mut event.fields,
                &self.operation_id,
                &self.operation,
                terminal,
            );
            event
                .fields
                .insert("rejection_reason".to_owned(), bounded(reason_code).into());
            self.context.emit(event);
        }
    }

    pub fn fail(mut self, error: &anyhow::Error) {
        let now_ms = self.observer.clock.now_ms();
        if let Some(terminal) = self.lifecycle.fail(now_ms) {
            let mut event = self
                .context
                .error_event("compute.failed", "calculation failed", error);
            add_terminal_fields(
                &mut event.fields,
                &self.operation_id,
                &self.operation,
                terminal,
            );
            self.context.emit(event);
        }
    }
}

impl Drop for ComputeGuard {
    fn drop(&mut self) {
        let now_ms = self.observer.clock.now_ms();
        let Some(terminal) = self.lifecycle.cancel(now_ms) else {
            return;
        };
        let mut event = self.context.event(
            tracing::Level::WARN,
            "compute.cancelled",
            "calculation guard dropped without a terminal outcome",
        );
        add_terminal_fields(
            &mut event.fields,
            &self.operation_id,
            &self.operation,
            terminal,
        );
        self.context.emit(event);
    }
}

impl ComputeOperation {
    fn context(&self, mut context: ModuleContext) -> ModuleContext {
        if let Some(value) = self.symbol.as_ref() {
            context = context.with_symbol(value);
        }
        if let Some(value) = self.window_id.as_ref() {
            context = context.with_window_id(value);
        }
        if let Some(value) = self.event_id.as_ref() {
            context = context.with_event_id(value);
        }
        if let Some(value) = self.dataset_id.as_ref() {
            context = context.with_dataset_id(value);
        }
        if let Some(value) = self.model_id.as_ref() {
            context = context.with_model_id(value);
        }
        if let Some(value) = self.protocol_version.as_ref() {
            context = context.with_protocol_version(value);
        }
        if let Some(value) = self.build_sha.as_ref() {
            context = context.with_build_sha(value);
        }
        context
    }
}

fn add_common_fields(
    fields: &mut BTreeMap<String, Value>,
    operation_id: &str,
    operation: &ComputeOperation,
) {
    fields.insert("operation_id".to_owned(), operation_id.to_owned().into());
    fields.insert("phase".to_owned(), operation.phase.clone().into());
    fields.insert(
        "inputs".to_owned(),
        serde_json::to_value(&operation.inputs).unwrap_or(Value::Array(Vec::new())),
    );
}

fn add_terminal_fields(
    fields: &mut BTreeMap<String, Value>,
    operation_id: &str,
    operation: &ComputeOperation,
    terminal: ComputeTerminal,
) {
    add_common_fields(fields, operation_id, operation);
    fields.insert(
        "status".to_owned(),
        serde_json::to_value(terminal.status).unwrap_or(Value::Null),
    );
    fields.insert("latency_ms".to_owned(), terminal.latency_ms.into());
}

fn bounded(value: impl Into<String>) -> String {
    value.into().chars().take(MAX_METADATA_TEXT).collect()
}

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
