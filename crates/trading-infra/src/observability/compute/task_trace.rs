//! Thread-local, bounded evidence; never an input to model or quality gates.
use super::ComputeIntervalTimer;
use serde::Serialize;
use std::{cell::RefCell, marker::PhantomData, rc::Rc, time::Instant};

const LIMIT: usize = 256;
thread_local! { static TRACE: RefCell<Option<ActiveTrace>> = const { RefCell::new(None) }; }
#[cfg(test)]
thread_local! { static SETUP_DELAY: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) }; }

#[derive(Debug, Clone, Serialize)]
pub struct StageRecord {
    pub id: u64,
    pub parent_id: Option<u64>,
    pub phase: String,
    pub event_id: Option<String>,
    pub start_us: u64,
    pub end_us: u64,
    pub wall_us: u64,
    /// Entry/clock/metadata construction time, not proof of an allocator or OS wait.
    pub setup_wall_us: u64,
    pub thread_cpu_us: Option<u64>,
    pub panicked: bool,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct TaskTraceSummary {
    pub stages: Vec<StageRecord>,
    pub elapsed_us: u64,
    pub covered_us: u64,
    pub uncovered_us: u64,
    pub leaf_covered_us: u64,
    pub unattributed_us: u64,
    pub omitted_stages: u64,
    pub unfinished_stages: usize,
}
struct ActiveTrace {
    origin: Instant,
    next_id: u64,
    stack: Vec<(u64, Option<String>)>,
    stages: Vec<StageRecord>,
    omitted: u64,
}
pub struct TaskTraceCapture {
    _same_thread: PhantomData<Rc<()>>,
}
impl TaskTraceCapture {
    pub fn begin() -> Self {
        Self::begin_at(Instant::now())
    }

    /// Anchor coverage to the enclosing task timer, not capture initialization.
    /// Earlier time is explicitly uncovered; this does not diagnose its cause.
    pub fn begin_at(origin: Instant) -> Self {
        TRACE.with(|trace| {
            assert!(trace.borrow().is_none(), "task trace already active");
            *trace.borrow_mut() = Some(ActiveTrace {
                origin,
                next_id: 0,
                stack: Vec::new(),
                stages: Vec::new(),
                omitted: 0,
            });
        });
        Self {
            _same_thread: PhantomData,
        }
    }
    pub fn finish(self) -> TaskTraceSummary {
        let active = TRACE
            .with(|trace| trace.borrow_mut().take())
            .expect("active capture");
        let elapsed_us = micros(active.origin);
        let mut intervals: Vec<_> = active
            .stages
            .iter()
            .map(|s| (s.start_us, s.end_us.min(elapsed_us)))
            .collect();
        intervals.sort_unstable();
        let (mut end, mut covered_us) = (0, 0_u64);
        for (start, stop) in intervals {
            covered_us = covered_us.saturating_add(stop.saturating_sub(start.max(end)));
            end = end.max(stop);
        }
        let parents: std::collections::BTreeSet<_> =
            active.stages.iter().filter_map(|s| s.parent_id).collect();
        let mut leaves: Vec<_> = active
            .stages
            .iter()
            .filter(|s| !parents.contains(&s.id))
            .map(|s| (s.start_us, s.end_us.min(elapsed_us)))
            .collect();
        leaves.sort_unstable();
        let (mut end, mut leaf_covered_us) = (0, 0_u64);
        for (start, stop) in leaves {
            leaf_covered_us = leaf_covered_us.saturating_add(stop.saturating_sub(start.max(end)));
            end = end.max(stop);
        }
        TaskTraceSummary {
            stages: active.stages,
            elapsed_us,
            covered_us,
            uncovered_us: elapsed_us.saturating_sub(covered_us),
            leaf_covered_us,
            unattributed_us: elapsed_us.saturating_sub(leaf_covered_us),
            omitted_stages: active.omitted,
            unfinished_stages: active.stack.len(),
        }
    }
}
impl Drop for TaskTraceCapture {
    fn drop(&mut self) {
        TRACE.with(|trace| {
            trace.borrow_mut().take();
        });
    }
}

pub struct DiagnosticStage {
    record: Option<StageRecord>,
    timer: Option<ComputeIntervalTimer>,
    _same_thread: PhantomData<Rc<()>>,
}
impl DiagnosticStage {
    pub fn start(phase: &str, event_id: Option<&str>) -> Self {
        let recorded = TRACE.with(|trace| {
            let mut trace = trace.borrow_mut();
            let active = trace.as_mut()?;
            if active.next_id >= LIMIT as u64 {
                active.omitted += 1;
                return None;
            }
            // Bracket metadata construction too: otherwise a pause here vanishes
            // from the phase wall/CPU counters and becomes an unexplained gap.
            let start_us = micros(active.origin);
            let timer = ComputeIntervalTimer::start();
            active.next_id += 1;
            #[cfg(test)]
            SETUP_DELAY.with(|delay| std::thread::sleep(delay.get()));
            let parent_id = active.stack.last().map(|(id, _)| *id);
            let event_id = event_id
                .map(str::to_owned)
                .or_else(|| active.stack.last().and_then(|(_, event)| event.clone()));
            active.stack.push((active.next_id, event_id.clone()));
            let phase = phase.chars().take(128).collect();
            Some((
                StageRecord {
                    id: active.next_id,
                    parent_id,
                    phase,
                    event_id,
                    start_us,
                    end_us: 0,
                    wall_us: 0,
                    setup_wall_us: micros(active.origin).saturating_sub(start_us),
                    thread_cpu_us: None,
                    panicked: false,
                },
                timer,
            ))
        });
        let (record, timer) = match recorded {
            Some((record, timer)) => (Some(record), Some(timer)),
            None => (None, None),
        };
        Self {
            record,
            timer,
            _same_thread: PhantomData,
        }
    }
}
impl Drop for DiagnosticStage {
    fn drop(&mut self) {
        let Some(mut record) = self.record.take() else {
            return;
        };
        let timing = self.timer.take().expect("stage timer").finish();
        record.wall_us = timing.wall_us;
        record.thread_cpu_us = timing.thread_cpu_us;
        record.panicked = std::thread::panicking();
        TRACE.with(|trace| {
            if let Some(active) = trace.borrow_mut().as_mut() {
                record.end_us = micros(active.origin);
                // A trace guard is !Send; normal and panic unwinding are LIFO.
                active.stack.pop();
                active.stages.push(record);
            }
        });
    }
}
fn micros(origin: Instant) -> u64 {
    origin.elapsed().as_micros().min(u64::MAX as u128) as u64
}

pub struct DiagnosticMutexGuard<'a, T> {
    guard: Option<std::sync::MutexGuard<'a, T>>,
    held: Option<DiagnosticStage>,
}
impl<T> std::ops::Deref for DiagnosticMutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.guard.as_ref().expect("held mutex")
    }
}
impl<T> std::ops::DerefMut for DiagnosticMutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.guard.as_mut().expect("held mutex")
    }
}
impl<T> Drop for DiagnosticMutexGuard<'_, T> {
    fn drop(&mut self) {
        drop(self.guard.take());
        drop(self.held.take());
    }
}
pub fn diagnostic_mutex_lock<'a, T>(
    mutex: &'a std::sync::Mutex<T>,
    name: &str,
) -> std::sync::LockResult<DiagnosticMutexGuard<'a, T>> {
    let wait = DiagnosticStage::start(&format!("{name}.wait"), None);
    let acquired = mutex.lock();
    drop(wait);
    let held = Some(DiagnosticStage::start(&format!("{name}.hold"), None));
    match acquired {
        Ok(guard) => Ok(DiagnosticMutexGuard {
            guard: Some(guard),
            held,
        }),
        Err(error) => Err(std::sync::PoisonError::new(DiagnosticMutexGuard {
            guard: Some(error.into_inner()),
            held,
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_metadata_setup_is_not_an_unmeasured_gap() {
        let capture = TaskTraceCapture::begin();
        SETUP_DELAY.with(|delay| delay.set(std::time::Duration::from_millis(400)));
        let stage = DiagnosticStage::start("diagnostic.setup", Some("depth:setup:1"));
        SETUP_DELAY.with(|delay| delay.set(std::time::Duration::ZERO));
        drop(stage);
        let trace = capture.finish();
        let stage = &trace.stages[0];
        assert!(
            stage.wall_us >= 390_000,
            "setup escaped stage timing: {trace:?}"
        );
        let json = serde_json::to_value(stage).unwrap();
        assert!(json["setup_wall_us"].as_u64().unwrap_or(0) >= 390_000);
        assert!(trace.uncovered_us < 100_000, "{trace:?}");
        assert_eq!(stage.event_id.as_deref(), Some("depth:setup:1"));
    }
}
