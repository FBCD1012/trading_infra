use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Instant,
};

use trading_infra::observability::compute::ComputeIntervalTimer;

struct ComputeJob<I> {
    sequence: u64,
    generation: u64,
    event_id: String,
    submitted_at: Instant,
    input: I,
}

pub(crate) struct ComputeCompletion<O> {
    pub sequence: u64,
    pub generation: u64,
    pub event_id: String,
    pub output: Result<O, String>,
    pub queue_wait_us: u64,
    pub wall_us: u64,
    pub thread_cpu_us: Option<u64>,
    submitted_at: Instant,
    completed_at: Instant,
}

pub(crate) struct DrainBatch<O> {
    pub committed: Vec<ComputeCompletion<O>>,
    pub stale: Vec<ComputeCompletion<O>>,
}

impl<O> ComputeCompletion<O> {
    pub fn total_age_us(&self) -> u64 {
        self.submitted_at
            .elapsed()
            .as_micros()
            .min(u64::MAX as u128) as u64
    }

    pub fn reorder_wait_us(&self) -> u64 {
        self.completed_at
            .elapsed()
            .as_micros()
            .min(u64::MAX as u128) as u64
    }
}

pub(crate) enum SubmitError<I> {
    Saturated { input: I },
    Closed { input: I },
}

impl<I> fmt::Debug for SubmitError<I> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Saturated { .. } => "SubmitError::Saturated",
            Self::Closed { .. } => "SubmitError::Closed",
        })
    }
}

pub(crate) struct OrderedComputePool<I: Send + 'static, O: Send + 'static> {
    senders: Vec<mpsc::SyncSender<ComputeJob<I>>>,
    completed_rx: mpsc::Receiver<ComputeCompletion<O>>,
    threads: Vec<JoinHandle<()>>,
    next_worker: AtomicUsize,
    next_submit_sequence: Mutex<u64>,
    next_commit_sequence: u64,
    ready: BTreeMap<u64, ComputeCompletion<O>>,
    in_flight: Arc<AtomicUsize>,
    capacity: usize,
}

impl<I: Send + 'static, O: Send + 'static> OrderedComputePool<I, O> {
    pub fn start(
        name: &str,
        worker_count: usize,
        capacity: usize,
        compute: impl Fn(I) -> Result<O, String> + Send + Sync + 'static,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let worker_count = worker_count.max(1);
        let capacity = capacity.max(1);
        let compute = Arc::new(compute);
        let notify = Arc::new(notify);
        let (completed_tx, completed_rx) = mpsc::channel();
        let mut senders = Vec::with_capacity(worker_count);
        let mut threads = Vec::with_capacity(worker_count);
        for index in 0..worker_count {
            let (sender, receiver) = mpsc::sync_channel::<ComputeJob<I>>(capacity);
            let completed_tx = completed_tx.clone();
            let compute = Arc::clone(&compute);
            let notify = Arc::clone(&notify);
            let thread = std::thread::Builder::new()
                .name(format!("{name}-{index}"))
                .spawn(move || {
                    while let Ok(job) = receiver.recv() {
                        let queue_wait_us =
                            job.submitted_at.elapsed().as_micros().min(u64::MAX as u128) as u64;
                        let timer = ComputeIntervalTimer::start();
                        let output = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            compute(job.input)
                        }))
                        .unwrap_or_else(|_| Err("delta compute worker panicked".to_string()));
                        let measured = timer.finish();
                        if completed_tx
                            .send(ComputeCompletion {
                                sequence: job.sequence,
                                generation: job.generation,
                                event_id: job.event_id,
                                output,
                                queue_wait_us,
                                wall_us: measured.wall_us,
                                thread_cpu_us: measured.thread_cpu_us,
                                submitted_at: job.submitted_at,
                                completed_at: Instant::now(),
                            })
                            .is_err()
                        {
                            break;
                        }
                        notify();
                    }
                })?;
            senders.push(sender);
            threads.push(thread);
        }
        drop(completed_tx);
        Ok(Self {
            senders,
            completed_rx,
            threads,
            next_worker: AtomicUsize::new(0),
            next_submit_sequence: Mutex::new(0),
            next_commit_sequence: 0,
            ready: BTreeMap::new(),
            in_flight: Arc::new(AtomicUsize::new(0)),
            capacity,
        })
    }

    pub fn try_submit(
        &self,
        generation: u64,
        event_id: String,
        input: I,
    ) -> Result<u64, SubmitError<I>> {
        if self
            .in_flight
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < self.capacity).then_some(current + 1)
            })
            .is_err()
        {
            return Err(SubmitError::Saturated { input });
        }

        let mut sequence = self
            .next_submit_sequence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let assigned = *sequence;
        let mut job = Some(ComputeJob {
            sequence: assigned,
            generation,
            event_id,
            submitted_at: Instant::now(),
            input,
        });
        let start = self.next_worker.fetch_add(1, Ordering::Relaxed);
        let mut disconnected = 0;
        for offset in 0..self.senders.len() {
            let index = (start + offset) % self.senders.len();
            match self.senders[index].try_send(job.take().expect("job retained until sent")) {
                Ok(()) => {
                    *sequence = sequence.wrapping_add(1);
                    return Ok(assigned);
                }
                Err(mpsc::TrySendError::Full(returned)) => job = Some(returned),
                Err(mpsc::TrySendError::Disconnected(returned)) => {
                    disconnected += 1;
                    job = Some(returned);
                }
            }
        }
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        let input = job.expect("unsent job is returned").input;
        if disconnected == self.senders.len() {
            Err(SubmitError::Closed { input })
        } else {
            Err(SubmitError::Saturated { input })
        }
    }

    pub fn drain_ready(&mut self, current_generation: u64) -> DrainBatch<O> {
        while let Ok(completion) = self.completed_rx.try_recv() {
            self.ready.insert(completion.sequence, completion);
        }
        let mut committed = Vec::new();
        let mut stale = Vec::new();
        while let Some(completion) = self.ready.remove(&self.next_commit_sequence) {
            self.next_commit_sequence = self.next_commit_sequence.wrapping_add(1);
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            if completion.generation == current_generation {
                committed.push(completion);
            } else {
                stale.push(completion);
            }
        }
        DrainBatch { committed, stale }
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn shutdown(mut self) -> anyhow::Result<()> {
        self.close_and_join()
    }

    pub fn close_and_join(&mut self) -> anyhow::Result<()> {
        self.senders.clear();
        for thread in self.threads.drain(..) {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("delta compute worker shutdown panicked"))?;
        }
        Ok(())
    }
}

impl<I: Send + 'static, O: Send + 'static> Drop for OrderedComputePool<I, O> {
    fn drop(&mut self) {
        self.senders.clear();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy)]
    struct DelayedValue {
        value: u64,
        delay: Duration,
    }

    fn test_pool(capacity: usize) -> OrderedComputePool<DelayedValue, u64> {
        OrderedComputePool::start(
            "delta-test",
            2,
            capacity,
            |input: DelayedValue| {
                std::thread::sleep(input.delay);
                Ok(input.value)
            },
            || {},
        )
        .unwrap()
    }

    #[test]
    fn reverse_completion_is_committed_in_source_order() {
        let mut pool = test_pool(4);
        let first = pool
            .try_submit(
                8,
                "depth:first".into(),
                DelayedValue {
                    value: 1,
                    delay: Duration::from_millis(80),
                },
            )
            .unwrap();
        let second = pool
            .try_submit(
                8,
                "depth:second".into(),
                DelayedValue {
                    value: 2,
                    delay: Duration::from_millis(1),
                },
            )
            .unwrap();
        assert!(first < second);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut committed = Vec::new();
        while committed.len() < 2 && Instant::now() < deadline {
            committed.extend(pool.drain_ready(8).committed);
            std::thread::yield_now();
        }

        assert_eq!(
            committed
                .iter()
                .map(|result| result.output.as_ref().copied().unwrap())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        pool.shutdown().unwrap();
    }

    #[test]
    fn old_generation_completion_is_discarded_before_commit() {
        let mut pool = test_pool(2);
        pool.try_submit(
            2,
            "depth:old".into(),
            DelayedValue {
                value: 7,
                delay: Duration::ZERO,
            },
        )
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let batch = loop {
            let batch = pool.drain_ready(4);
            if batch.stale.len() == 1 || Instant::now() >= deadline {
                break batch;
            }
            std::thread::yield_now();
        };

        assert_eq!(batch.stale.len(), 1);
        assert!(batch.committed.is_empty());
        pool.shutdown().unwrap();
    }

    #[test]
    fn saturated_pool_rejects_immediately_without_waiting() {
        let pool = test_pool(1);
        pool.try_submit(
            2,
            "depth:slow".into(),
            DelayedValue {
                value: 1,
                delay: Duration::from_millis(200),
            },
        )
        .unwrap();

        let started = Instant::now();
        let rejected = pool.try_submit(
            2,
            "depth:rejected".into(),
            DelayedValue {
                value: 2,
                delay: Duration::ZERO,
            },
        );
        assert!(matches!(rejected, Err(SubmitError::Saturated { .. })));
        assert!(started.elapsed() < Duration::from_millis(20));
        drop(pool);
    }
}
