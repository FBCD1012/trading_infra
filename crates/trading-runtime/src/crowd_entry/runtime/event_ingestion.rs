use super::*;

pub(super) fn replace_latest_event<T>(sender: &watch::Sender<Option<Arc<T>>>, event: T) {
    sender.send_replace(Some(Arc::new(event)));
}

pub(super) fn spawn_event_forwarder(
    client: CrowdEntryLiquidityClient,
    sender: watch::Sender<Option<Arc<LiquidityApiEventV1>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut unavailable = false;
        loop {
            let stream_sender = sender.clone();
            let mut received_event = false;
            let _stream_exit = client
                .consume_events(|event| {
                    received_event = true;
                    if matches!(
                        &event.payload,
                        LiquidityApiEventPayloadV1::SnapshotUpdated { .. }
                    ) {
                        replace_latest_event(&stream_sender, event);
                    }
                    Ok(())
                })
                .await;
            if sender.is_closed() {
                return;
            }
            match observe_stream_cycle(&mut unavailable, received_event) {
                AvailabilityTransition::Degraded => {
                    eprintln!("[暂停] 行情事件流中断 · 正在重连");
                }
                AvailabilityTransition::Recovered => {
                    println!("[恢复] 行情事件流已恢复");
                }
                AvailabilityTransition::Unchanged => {}
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
}

pub(super) fn spawn_wall_v2_event_forwarder(
    client: CrowdEntryLiquidityClient,
    sender: tokio::sync::mpsc::UnboundedSender<LiquidityApiEventV2>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut unavailable = false;
        loop {
            let stream_sender = sender.clone();
            let mut received_event = false;
            let _stream_exit = client
                .consume_wall_v2_events(|event| {
                    received_event = true;
                    stream_sender
                        .send(event)
                        .map_err(|_| anyhow::anyhow!("Crowd Entry wall V2 receiver closed"))
                })
                .await;
            if sender.is_closed() {
                return;
            }
            match observe_stream_cycle(&mut unavailable, received_event) {
                AvailabilityTransition::Degraded => {
                    eprintln!("[墙V2] 生命周期事件流中断 · 正在重连");
                }
                AvailabilityTransition::Recovered => {
                    println!("[墙V2] 生命周期事件流已恢复");
                }
                AvailabilityTransition::Unchanged => {}
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
}

impl RuntimeState {
    pub(super) fn process_event(
        &mut self,
        event: LiquidityApiEventV1,
        observed_at_ms: i64,
    ) -> anyhow::Result<()> {
        if let LiquidityApiEventPayloadV1::SnapshotUpdated { snapshot } = event.payload {
            self.process_snapshot(
                LiquidityApiSnapshotV1 {
                    agg_trade_transport: None,
                    schema_version: event.schema_version,
                    generated_at: event.generated_at,
                    symbol: event.symbol,
                    refresh_ms: event.refresh_ms,
                    snapshot,
                },
                observed_at_ms,
            )?;
        }
        Ok(())
    }

    pub(super) fn update_open_interest(&mut self, snapshot: &OpenInterestSnapshotV1) {
        update_open_interest_history(&mut self.previous_oi, &mut self.latest_oi, snapshot);
    }
}

pub(super) fn update_open_interest_history(
    previous: &mut Option<OpenInterestObservation>,
    latest: &mut Option<OpenInterestObservation>,
    snapshot: &OpenInterestSnapshotV1,
) {
    let (Some(value), Some(observed_at)) = (snapshot.value, snapshot.observed_at) else {
        return;
    };
    let observed_at_ms = observed_at.timestamp_millis();
    if latest.is_some_and(|latest| observed_at_ms <= latest.observed_at_ms) {
        return;
    }
    *previous = *latest;
    *latest = Some(OpenInterestObservation {
        value,
        observed_at_ms,
    });
}
