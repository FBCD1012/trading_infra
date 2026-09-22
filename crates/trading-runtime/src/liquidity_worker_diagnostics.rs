//! Fixed-size, nonblocking diagnostic snapshots. Never used by quality gates.
use std::{
    sync::Mutex,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};
use trading_infra::observability::compute::{
    ComputeIntervalMeasurement, SLOW_COMPUTE_THRESHOLD_US, TaskTraceSummary,
};

static NEXT_WORKER_INSTANCE: AtomicU64 = AtomicU64::new(1);

pub(crate) struct TaskCompletion {
    pub id: u64,
    pub kind: TaskKind,
    pub epoch: u64,
    pub queue_wait_us: u64,
    pub measured: ComputeIntervalMeasurement,
    pub panicked: bool,
}

#[derive(Clone, Copy)]
#[repr(u64)]
pub(crate) enum TaskKind {
    Other,
    Depth,
    Trade,
    RecoveredTrades,
    Tick,
}

impl TaskKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Other => "other",
            Self::Depth => "depth",
            Self::Trade => "trade",
            Self::RecoveredTrades => "recovered_trades",
            Self::Tick => "tick",
        }
    }
    fn from_number(n: u64) -> Self {
        match n {
            1 => Self::Depth,
            2 => Self::Trade,
            3 => Self::RecoveredTrades,
            4 => Self::Tick,
            _ => Self::Other,
        }
    }
}

#[derive(Default)]
struct AtomicTask {
    id: AtomicU64,
    kind: AtomicU64,
    epoch: AtomicU64,
    started_us: AtomicU64,
    queue_wait_us: AtomicU64,
    wall_us: AtomicU64,
    cpu_plus_one: AtomicU64,
    panicked: AtomicU64,
}

#[derive(Clone, Copy)]
struct TaskRecord {
    id: u64,
    kind: TaskKind,
    epoch: u64,
    started_us: u64,
    queue_wait_us: u64,
    wall_us: u64,
    thread_cpu_us: Option<u64>,
    panicked: bool,
}
impl AtomicTask {
    fn store(&self, r: TaskRecord) {
        self.id.store(r.id, Ordering::SeqCst);
        self.kind.store(r.kind as u64, Ordering::SeqCst);
        self.epoch.store(r.epoch, Ordering::SeqCst);
        self.started_us.store(r.started_us, Ordering::SeqCst);
        self.queue_wait_us.store(r.queue_wait_us, Ordering::SeqCst);
        self.wall_us.store(r.wall_us, Ordering::SeqCst);
        self.cpu_plus_one.store(
            r.thread_cpu_us.map(|n| n.saturating_add(1)).unwrap_or(0),
            Ordering::SeqCst,
        );
        self.panicked.store(u64::from(r.panicked), Ordering::SeqCst);
    }
    fn load(&self) -> Option<TaskRecord> {
        let id = self.id.load(Ordering::SeqCst);
        (id != 0).then(|| TaskRecord {
            id,
            kind: TaskKind::from_number(self.kind.load(Ordering::SeqCst)),
            epoch: self.epoch.load(Ordering::SeqCst),
            started_us: self.started_us.load(Ordering::SeqCst),
            queue_wait_us: self.queue_wait_us.load(Ordering::SeqCst),
            wall_us: self.wall_us.load(Ordering::SeqCst),
            thread_cpu_us: self.cpu_plus_one.load(Ordering::SeqCst).checked_sub(1),
            panicked: self.panicked.load(Ordering::SeqCst) != 0,
        })
    }
}

pub(crate) struct WorkerDiagnostics {
    instance_id: u64,
    origin: Instant,
    last_debug_us: AtomicU64,
    version: AtomicU64,
    next_id: AtomicU64,
    active: AtomicTask,
    last: AtomicTask,
    max: AtomicTask,
    max_trace: Mutex<Option<(u64, TaskTraceSummary)>>,
}
impl Default for WorkerDiagnostics {
    fn default() -> Self {
        Self {
            instance_id: NEXT_WORKER_INSTANCE.fetch_add(1, Ordering::Relaxed),
            origin: Instant::now(),
            last_debug_us: AtomicU64::new(0),
            version: AtomicU64::new(0),
            next_id: AtomicU64::new(1),
            active: AtomicTask::default(),
            last: AtomicTask::default(),
            max: AtomicTask::default(),
            max_trace: Mutex::new(None),
        }
    }
}
impl WorkerDiagnostics {
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn emit_completion(&self, worker_name: &str, task: TaskCompletion) {
        self.emit_completion_traced(worker_name, task, None);
    }
    pub fn emit_completion_traced(
        &self,
        worker_name: &str,
        task: TaskCompletion,
        trace: Option<&TaskTraceSummary>,
    ) {
        // Do not normalize/serialize a DEBUG event for every trade task just
        // to have the subscriber sample it afterwards. At most one local
        // summary per worker per second; slow events are never sampled here.
        let now = self.now_us();
        let last = self.last_debug_us.load(Ordering::Relaxed);
        if last == 0 || now.saturating_sub(last) >= 1_000_000 {
            self.last_debug_us.store(now.max(1), Ordering::Relaxed);
            tracing::debug!(target: "trading_runtime::liquidity_analysis_worker", event_code="worker.task_completed",worker=worker_name,
                worker_instance_id=self.instance_id,task_id=task.id,task_kind=task.kind.label(),
                epoch=task.epoch,queue_wait_us=task.queue_wait_us,wall_us=task.measured.wall_us,
                observability_fields=%serde_json::json!({"thread_cpu_us":task.measured.thread_cpu_us}),
                cpu_time_available=task.measured.thread_cpu_us.is_some(),panicked=task.panicked,
                "ordered task body finished");
        }
        if task.measured.wall_us >= SLOW_COMPUTE_THRESHOLD_US {
            tracing::warn!(target: "trading_runtime::liquidity_analysis_worker", event_code="worker.task_slow",worker=worker_name,
                worker_instance_id=self.instance_id,task_id=task.id,task_kind=task.kind.label(),
                epoch=task.epoch,queue_wait_us=task.queue_wait_us,wall_us=task.measured.wall_us,
                observability_fields=%serde_json::json!({"thread_cpu_us":task.measured.thread_cpu_us,"task_trace":trace,"trace_available":trace.is_some()}),
                cpu_time_available=task.measured.thread_cpu_us.is_some(),panicked=task.panicked,
                "slow ordered task instance={} task={} worker={} finished",self.instance_id,task.id,worker_name);
        }
        if task.panicked {
            // Panic evidence must survive DEBUG filtering even below the slow threshold.
            tracing::error!(target: "trading_runtime::liquidity_analysis_worker", event_code="worker.task_failed",worker=worker_name,
                worker_instance_id=self.instance_id,task_id=task.id,task_kind=task.kind.label(),
                epoch=task.epoch,queue_wait_us=task.queue_wait_us,wall_us=task.measured.wall_us,
                observability_fields=%serde_json::json!({"thread_cpu_us":task.measured.thread_cpu_us,"task_trace":trace,"trace_available":trace.is_some()}),
                cpu_time_available=task.measured.thread_cpu_us.is_some(),panicked=true,
                "failed ordered task instance={} task={} worker={}",self.instance_id,task.id,worker_name);
        }
    }
    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }
    fn now_us(&self) -> u64 {
        self.origin.elapsed().as_micros().min(u64::MAX as u128) as u64
    }
    // Only the ordered worker writes these records. SeqCst sequence validation
    // prevents readers from inventing a hybrid of two task identities.
    pub fn started(&self, id: u64, kind: TaskKind, epoch: u64, queue_wait_us: u64) {
        self.version.fetch_add(1, Ordering::SeqCst);
        self.active.store(TaskRecord {
            id,
            kind,
            epoch,
            queue_wait_us,
            started_us: self.now_us(),
            wall_us: 0,
            thread_cpu_us: None,
            panicked: false,
        });
        self.version.fetch_add(1, Ordering::SeqCst);
    }
    #[cfg(test)]
    pub fn finished(&self, measured: ComputeIntervalMeasurement, panicked: bool) {
        self.finished_with_trace(measured, panicked, None);
    }
    pub fn finished_with_trace(
        &self,
        measured: ComputeIntervalMeasurement,
        panicked: bool,
        trace: Option<&TaskTraceSummary>,
    ) {
        self.version.fetch_add(1, Ordering::SeqCst);
        if let Some(mut record) = self.active.load() {
            record.wall_us = measured.wall_us;
            record.thread_cpu_us = measured.thread_cpu_us;
            record.panicked = panicked;
            self.last.store(record);
            if self
                .max
                .load()
                .is_none_or(|old| record.wall_us > old.wall_us)
            {
                if let Ok(mut saved) = self.max_trace.try_lock() {
                    *saved = trace.map(|trace| (record.id, trace.clone()));
                }
                self.max.store(record);
            }
        }
        self.active.id.store(0, Ordering::SeqCst);
        self.version.fetch_add(1, Ordering::SeqCst);
    }
    pub fn snapshot(&self) -> serde_json::Value {
        for _ in 0..3 {
            let before = self.version.load(Ordering::SeqCst);
            if before & 1 != 0 {
                continue;
            }
            let (active, last, max) = (self.active.load(), self.last.load(), self.max.load());
            let now = self.now_us();
            if self.version.load(Ordering::SeqCst) != before {
                continue;
            }
            let saved = self
                .max_trace
                .try_lock()
                .ok()
                .and_then(|saved| saved.clone());
            let finished = |r: TaskRecord| serde_json::json!({"task_id":r.id,"kind":r.kind.label(),"epoch":r.epoch,"queue_wait_us":r.queue_wait_us,"wall_us":r.wall_us,"thread_cpu_us":r.thread_cpu_us,"outcome":if r.panicked {"panicked"} else {"completed"}});
            let max_record = max.map(|r| {
                let mut value = finished(r);
                let trace = saved
                    .as_ref()
                    .filter(|(id, _)| *id == r.id)
                    .map(|(_, trace)| trace);
                value["trace_available"] = trace.is_some().into();
                value["task_trace"] =
                    serde_json::to_value(trace).unwrap_or(serde_json::Value::Null);
                value
            });
            return serde_json::json!({
                "worker_instance_id":self.instance_id,
                "task_snapshot_available":true,
                "active_task":active.map(|r|serde_json::json!({"task_id":r.id,"kind":r.kind.label(),"epoch":r.epoch,"queue_wait_us":r.queue_wait_us,"age_us":now.saturating_sub(r.started_us),"age_clock":"monotonic"})),
                "last_completed_task":last.map(finished),"max_task":max_record
            });
        }
        serde_json::json!({"worker_instance_id":self.instance_id,"task_snapshot_available":false,"active_task":null,"last_completed_task":null,"max_task":null})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_worker_instances_have_distinct_diagnostic_identities() {
        let first = WorkerDiagnostics::default().snapshot();
        let second = WorkerDiagnostics::default().snapshot();
        assert!(first["worker_instance_id"].is_u64());
        assert_ne!(first["worker_instance_id"], second["worker_instance_id"]);
    }

    #[test]
    fn subsequent_fast_tasks_do_not_erase_maximum_or_zero_cpu() {
        let d = WorkerDiagnostics::default();
        d.started(d.next_id(), TaskKind::Depth, 2, 7);
        d.finished(
            ComputeIntervalMeasurement {
                wall_us: 476_000,
                thread_cpu_us: Some(0),
            },
            false,
        );
        d.started(d.next_id(), TaskKind::Tick, 2, 0);
        d.finished(
            ComputeIntervalMeasurement {
                wall_us: 1,
                thread_cpu_us: None,
            },
            false,
        );
        let s = d.snapshot();
        assert_eq!(s["max_task"]["wall_us"], 476_000);
        assert_eq!(s["max_task"]["thread_cpu_us"], 0);
        assert!(s["last_completed_task"]["thread_cpu_us"].is_null());
        assert_eq!(s["last_completed_task"]["kind"], "tick");
    }

    #[test]
    fn an_in_progress_record_update_is_unavailable_not_mixed() {
        let d = WorkerDiagnostics::default();
        d.version.store(1, Ordering::SeqCst);
        let s = d.snapshot();
        assert_eq!(s["task_snapshot_available"], false);
        assert!(s["active_task"].is_null());
    }
}
