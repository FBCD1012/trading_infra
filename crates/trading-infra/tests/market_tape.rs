use std::{
    fs::{self, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{TimeZone, Utc};
use trading_core::market_ingress::{MarketFeedKind, MarketFrameSourceV1};
use trading_infra::{
    market_tape::{MarketRawRecordKindV1, MarketTapeSet, MarketTapeSettings, RawMarketPayload},
    observability::ProcessIdentity,
};

fn temp_root(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "trading-market-tape-{label}-{}-{unique}",
        std::process::id()
    ))
}

fn settings(root: PathBuf) -> MarketTapeSettings {
    MarketTapeSettings {
        root,
        enabled_feeds: MarketFeedKind::ALL.into_iter().collect(),
        commit_interval: Duration::from_millis(5),
        batch_max_frames: 256,
        batch_max_bytes: 1_048_576,
        per_feed_queue_max_bytes: 67_108_864,
        max_frame_bytes: 8_388_608,
        max_uncommitted_age: Duration::from_secs(1),
        segment_max_bytes: 268_435_456,
        segment_max_age: Duration::from_secs(3_600),
        retention_days: 7,
        budget_bytes: 42_949_672_960,
        minimum_free_disk_bytes: 1,
    }
}

fn identity() -> ProcessIdentity {
    ProcessIdentity::with_ids("market-tape-test", "session-test", "run-test")
}

#[tokio::test]
async fn business_reader_only_observes_synced_raw_frames_in_order() {
    let root = temp_root("ordered");
    let (set, guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();
    let received_at = Utc.timestamp_millis_opt(1_790_000_000_000).unwrap();

    let first = ingress
        .append(
            generation,
            received_at,
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(br#"{"u":1}"#.to_vec()),
        )
        .await
        .unwrap();
    let second = ingress
        .append(
            generation,
            received_at + chrono::Duration::milliseconds(1),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Binary(vec![1, 2, 3, 4]),
        )
        .await
        .unwrap();

    let one = reader.next_committed().await.unwrap().unwrap();
    let two = reader.next_committed().await.unwrap().unwrap();
    assert_eq!(one.kind, MarketRawRecordKindV1::Data);
    assert_eq!(one.identity.as_ref().unwrap(), &first);
    assert_eq!(one.payload, RawMarketPayload::Text(br#"{"u":1}"#.to_vec()));
    assert_eq!(two.identity.as_ref().unwrap(), &second);
    assert_eq!(two.payload, RawMarketPayload::Binary(vec![1, 2, 3, 4]));
    assert_eq!(one.payload_sha256.len(), 64);

    reader.ack_consumed(&second).unwrap();
    reader.flush_checkpoint().unwrap();
    let health = set.health_snapshot();
    let stream = health
        .streams
        .iter()
        .find(|stream| stream.feed == MarketFeedKind::BookTicker)
        .unwrap();
    assert_eq!(stream.received_sequence, 2);
    assert_eq!(stream.durable_sequence, 2);
    assert_eq!(stream.consumed_sequence, 2);

    ingress
        .end_generation(generation, "test complete")
        .await
        .unwrap();
    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn restart_truncates_incomplete_tail_and_continues_sequence() {
    let root = temp_root("truncated-tail");
    let active_path;
    {
        let (set, guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
        let ingress = set.ingress(MarketFeedKind::AggTrade, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        let first = ingress
            .append(
                generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"first".to_vec()),
            )
            .await
            .unwrap();
        assert_eq!(first.ingress_sequence, 1);
        active_path = ingress.active_path().to_path_buf();
        guard.shutdown().await.unwrap();
    }
    OpenOptions::new()
        .append(true)
        .open(&active_path)
        .unwrap()
        .write_all(b"MKTAPE01\0\0")
        .unwrap();

    let (set, guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::AggTrade, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();
    let second = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"second".to_vec()),
        )
        .await
        .unwrap();
    assert_eq!(second.ingress_sequence, 2);
    assert!(ingress.recovered_truncated_bytes() > 0);
    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn complete_frame_checksum_corruption_fails_closed_on_restart() {
    let root = temp_root("checksum");
    let active_path;
    {
        let (set, guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
        let ingress = set.ingress(MarketFeedKind::Depth, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        ingress
            .append(
                generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"depth-frame".to_vec()),
            )
            .await
            .unwrap();
        active_path = ingress.active_path().to_path_buf();
        guard.shutdown().await.unwrap();
    }

    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&active_path)
        .unwrap();
    let end = file.seek(SeekFrom::End(0)).unwrap();
    file.seek(SeekFrom::Start(end - 1)).unwrap();
    file.write_all(&[0xFF]).unwrap();
    file.sync_data().unwrap();

    let (set, guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
    let error = set.ingress(MarketFeedKind::Depth, "BTCUSDT").unwrap_err();
    assert!(format!("{error:#}").contains("checksum"));
    let unaffected = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let generation = unaffected.start_generation().await.unwrap();
    unaffected
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"unaffected".to_vec()),
        )
        .await
        .unwrap();
    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn uncommitted_age_deadline_degrades_without_losing_committed_frames() {
    let root = temp_root("commit-timeout");
    let mut tape_settings = settings(root.clone());
    tape_settings.commit_interval = Duration::from_millis(10);
    tape_settings.max_uncommitted_age = Duration::from_millis(1);
    let (set, guard) = MarketTapeSet::open(tape_settings, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::Liquidation, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::Liquidation, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();
    let first = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"late-first".to_vec()),
        )
        .await
        .unwrap();
    let second = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"late-second".to_vec()),
        )
        .await
        .unwrap();

    let first_read = reader.next_committed().await.unwrap().unwrap();
    let second_read = reader.next_committed().await.unwrap().unwrap();
    assert_eq!(first_read.identity.as_ref(), Some(&first));
    assert_eq!(second_read.identity.as_ref(), Some(&second));
    reader.ack_consumed(&second).unwrap();
    reader.flush_checkpoint().unwrap();
    let health = set.health_snapshot();
    let stream = &health.streams[0];
    assert_eq!(stream.received_sequence, 2);
    assert_eq!(stream.durable_sequence, 2);
    assert!(stream.deadline_breaches >= 1);
    assert!(stream.deadline_degraded);
    assert!(stream.last_commit_oldest_age_us >= 1_000);
    assert!(stream.max_commit_oldest_age_us >= stream.last_commit_oldest_age_us);
    assert!(stream.last_commit_batch_frames >= 1);
    assert!(stream.last_commit_latency_us >= stream.last_commit_collect_us);
    assert!(stream.last_commit_latency_us >= stream.last_commit_write_us);
    assert!(stream.last_commit_latency_us >= stream.last_commit_sync_us);
    if stream.last_commit_thread_cpu_us.is_some() {
        assert!(stream.last_commit_collect_cpu_us.is_some());
        assert!(stream.last_commit_rotate_cpu_us.is_some());
        assert!(stream.last_commit_write_cpu_us.is_some());
        assert!(stream.last_commit_sync_cpu_us.is_some());
        assert!(stream.last_commit_bookkeeping_cpu_us.is_some());
    }
    assert_eq!(stream.sync_errors, 0);
    assert!(stream.fatal_error.is_none());
    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn late_frame_is_not_visible_before_its_durable_commit() {
    let root = temp_root("late-not-visible");
    let mut tape_settings = settings(root.clone());
    tape_settings.commit_interval = Duration::from_millis(50);
    tape_settings.max_uncommitted_age = Duration::from_millis(5);
    let (set, guard) = MarketTapeSet::open(tape_settings, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();

    let pending = ingress
        .enqueue(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"not-yet-durable".to_vec()),
        )
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(5), reader.next_committed())
            .await
            .is_err(),
        "reader exposed the frame before the delayed batch committed"
    );

    let identity = pending.committed().await.unwrap();
    let committed = reader.next_committed().await.unwrap().unwrap();
    assert_eq!(committed.identity.as_ref(), Some(&identity));
    reader.ack_consumed(&identity).unwrap();
    reader.flush_checkpoint().unwrap();
    let health = set.health_snapshot();
    assert!(health.streams[0].deadline_breaches >= 1);
    assert!(health.streams[0].fatal_error.is_none());

    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn verified_closed_segment_is_gzipped_and_reader_crosses_rotation() {
    let root = temp_root("rotation");
    let mut tape_settings = settings(root.clone());
    tape_settings.segment_max_bytes = 1;
    let (set, guard) = MarketTapeSet::open(tape_settings, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();

    let first = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"first".to_vec()),
        )
        .await
        .unwrap();
    let first_read = reader.next_committed().await.unwrap().unwrap();
    reader
        .ack_consumed(first_read.identity.as_ref().unwrap())
        .unwrap();
    reader.flush_checkpoint().unwrap();
    assert_eq!(first_read.identity.unwrap(), first);

    let second = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"second".to_vec()),
        )
        .await
        .unwrap();
    let second_read = reader.next_committed().await.unwrap().unwrap();
    reader
        .ack_consumed(second_read.identity.as_ref().unwrap())
        .unwrap();
    reader.flush_checkpoint().unwrap();
    assert_eq!(second_read.identity.unwrap(), second);

    ingress.end_generation(generation, "done").await.unwrap();
    guard.shutdown().await.unwrap();

    let closed = root.join("book_ticker/BTCUSDT/closed");
    let names = fs::read_dir(&closed)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(
        names
            .iter()
            .any(|name| name.ends_with(".market-tape-v1.gz"))
    );
    assert!(names.iter().any(|name| name.ends_with(".manifest.json")));
    assert!(!names.iter().any(|name| name.ends_with(".market-tape-v1")));
    let manifest_path = fs::read_dir(&closed)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".manifest.json"))
        })
        .unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(manifest_path).unwrap()).unwrap();
    assert!(manifest["last_sequence"].as_u64().is_some());
    assert!(manifest["last_generation"].as_u64().is_some());
    assert!(manifest["last_data_generation"].as_u64().is_some());
    assert!(manifest["last_received_at_ms"].as_u64().is_some());
    assert!(manifest["segment_epoch"].as_u64().is_some());

    fs::remove_file(root.join("book_ticker/BTCUSDT/consumer.checkpoint")).unwrap();
    let (reopened, reopened_guard) =
        MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
    let mut replay = reopened
        .reader(MarketFeedKind::BookTicker, "BTCUSDT")
        .unwrap();
    let first = replay.next_committed().await.unwrap().unwrap();
    assert_eq!(first.identity.as_ref().unwrap().ingress_sequence, 1);
    replay
        .ack_consumed(first.identity.as_ref().unwrap())
        .unwrap();
    let second = replay.next_committed().await.unwrap().unwrap();
    assert_eq!(second.identity.as_ref().unwrap().ingress_sequence, 2);
    replay
        .ack_consumed(second.identity.as_ref().unwrap())
        .unwrap();
    replay.flush_checkpoint().unwrap();
    reopened_guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn legacy_duplicate_epochs_are_ordered_and_the_next_epoch_advances() {
    let root = temp_root("restart-rotation-order");
    let mut rotating = settings(root.clone());
    rotating.segment_max_bytes = 1;

    {
        let (set, guard) = MarketTapeSet::open(rotating.clone(), identity()).unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();

        for frame in 0..6_u8 {
            let expected = u64::from(frame) + 1;
            let appended = ingress
                .append(
                    generation,
                    Utc::now(),
                    MarketFrameSourceV1::WebSocket,
                    RawMarketPayload::Binary(vec![frame]),
                )
                .await
                .unwrap();
            assert_eq!(appended.ingress_sequence, expected);
            let committed = reader.next_committed().await.unwrap().unwrap();
            assert_eq!(committed.identity.as_ref(), Some(&appended));
            reader.ack_consumed(&appended).unwrap();
            reader.flush_checkpoint().unwrap();
        }

        ingress
            .end_generation(generation, "run complete")
            .await
            .unwrap();
        guard.shutdown().await.unwrap();
    }

    let closed = root.join("book_ticker/BTCUSDT/closed");
    let mut gzip_paths = fs::read_dir(&closed)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".market-tape-v1.gz"))
        })
        .collect::<Vec<_>>();
    gzip_paths.sort();
    assert!(gzip_paths.len() >= 7);
    for (path, legacy_epoch) in gzip_paths.into_iter().rev().take(2).zip([2_u64, 1]) {
        let name = path.file_name().unwrap().to_string_lossy();
        let rest = name
            .strip_prefix("segment-")
            .unwrap()
            .split_once('-')
            .unwrap()
            .1;
        let renamed_gzip = path.with_file_name(format!("segment-{legacy_epoch:06}-{rest}"));
        let old_manifest = path.with_file_name(format!(
            "{}.manifest.json",
            name.strip_suffix(".market-tape-v1.gz").unwrap()
        ));
        let renamed_manifest = path.with_file_name(format!(
            "segment-{legacy_epoch:06}-{}.manifest.json",
            rest.strip_suffix(".market-tape-v1.gz").unwrap()
        ));
        fs::rename(&path, renamed_gzip).unwrap();
        fs::rename(old_manifest, &renamed_manifest).unwrap();
        let mut legacy_manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&renamed_manifest).unwrap()).unwrap();
        let object = legacy_manifest.as_object_mut().unwrap();
        object.remove("last_sequence");
        object.remove("last_generation");
        object.remove("last_data_generation");
        object.remove("last_received_at_ms");
        object.remove("segment_epoch");
        fs::write(
            &renamed_manifest,
            serde_json::to_vec_pretty(&legacy_manifest).unwrap(),
        )
        .unwrap();
    }

    let archived_epochs = || {
        fs::read_dir(&closed)
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.ends_with(".market-tape-v1.gz")
                    .then(|| {
                        name.strip_prefix("segment-")?
                            .split_once('-')?
                            .0
                            .parse::<u64>()
                            .ok()
                    })
                    .flatten()
            })
            .collect::<Vec<_>>()
    };
    let epochs_before_restart = archived_epochs();
    let segment_one_count = epochs_before_restart
        .iter()
        .filter(|epoch| **epoch == 1)
        .count();
    assert!(
        segment_one_count >= 2,
        "the legacy regression fixture must contain duplicate epoch-one segments"
    );
    let max_epoch_before_restart = *epochs_before_restart.iter().max().unwrap();

    let (set, guard) = MarketTapeSet::open(rotating, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();
    let next = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"after-restart".to_vec()),
        )
        .await
        .unwrap();
    assert_eq!(next.ingress_sequence, 7);
    let committed = reader.next_committed().await.unwrap().unwrap();
    assert_eq!(committed.identity.as_ref(), Some(&next));
    reader.ack_consumed(&next).unwrap();
    reader.flush_checkpoint().unwrap();
    guard.shutdown().await.unwrap();

    let max_epoch_after_restart = fs::read_dir(&closed)
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.ends_with(".market-tape-v1.gz")
                .then(|| {
                    name.strip_prefix("segment-")?
                        .split_once('-')?
                        .0
                        .parse::<u64>()
                        .ok()
                })
                .flatten()
        })
        .max()
        .unwrap();
    assert!(
        max_epoch_after_restart > max_epoch_before_restart,
        "the restarted writer must continue after the greatest archived epoch"
    );
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn restart_skips_consumed_archives_instead_of_revalidating_full_history() {
    let root = temp_root("fast-restart");
    let mut rotating = settings(root.clone());
    rotating.segment_max_bytes = 1;

    {
        let (set, guard) = MarketTapeSet::open(rotating.clone(), identity()).unwrap();
        let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        for frame in 0..4_u8 {
            let appended = ingress
                .append(
                    generation,
                    Utc::now(),
                    MarketFrameSourceV1::WebSocket,
                    RawMarketPayload::Binary(vec![frame]),
                )
                .await
                .unwrap();
            let committed = reader.next_committed().await.unwrap().unwrap();
            assert_eq!(committed.identity.as_ref(), Some(&appended));
            reader.ack_consumed(&appended).unwrap();
            reader.flush_checkpoint().unwrap();
        }
        ingress
            .end_generation(generation, "fixture complete")
            .await
            .unwrap();
        guard.shutdown().await.unwrap();
    }

    let closed = root.join("book_ticker/BTCUSDT/closed");
    let mut gzip_paths = fs::read_dir(&closed)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".market-tape-v1.gz"))
        })
        .collect::<Vec<_>>();
    gzip_paths.sort();
    assert!(gzip_paths.len() >= 2);
    let oldest = &gzip_paths[0];
    let mut bytes = fs::read(oldest).unwrap();
    bytes[0] ^= 0xff;
    fs::write(oldest, bytes).unwrap();

    let (set, guard) = MarketTapeSet::open(rotating, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();
    let appended = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"after-fast-restart".to_vec()),
        )
        .await
        .unwrap();
    assert_eq!(appended.ingress_sequence, 5);
    let committed = reader.next_committed().await.unwrap().unwrap();
    assert_eq!(committed.identity.as_ref(), Some(&appended));
    reader.ack_consumed(&appended).unwrap();
    reader.flush_checkpoint().unwrap();

    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn legacy_archive_with_empty_active_tail_starts_a_new_invalidation_generation() {
    let root = temp_root("legacy-empty-active");
    let mut rotating = settings(root.clone());
    rotating.segment_max_bytes = 1;

    {
        let (set, guard) = MarketTapeSet::open(rotating.clone(), identity()).unwrap();
        let ingress = set.ingress(MarketFeedKind::Depth, "BTCUSDT").unwrap();
        let mut reader = set.reader(MarketFeedKind::Depth, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        let appended = ingress
            .append(
                generation,
                Utc::now(),
                MarketFrameSourceV1::WebSocket,
                RawMarketPayload::Text(b"legacy".to_vec()),
            )
            .await
            .unwrap();
        let committed = reader.next_committed().await.unwrap().unwrap();
        assert_eq!(committed.identity.as_ref(), Some(&appended));
        reader.ack_consumed(&appended).unwrap();
        reader.flush_checkpoint().unwrap();
        ingress.end_generation(generation, "done").await.unwrap();
        guard.shutdown().await.unwrap();
    }

    let stream = root.join("depth/BTCUSDT");
    for entry in fs::read_dir(stream.join("closed")).unwrap() {
        let path = entry.unwrap().path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".manifest.json"))
        {
            continue;
        }
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let object = manifest.as_object_mut().unwrap();
        object.remove("last_sequence");
        object.remove("last_generation");
        object.remove("last_data_generation");
        object.remove("last_received_at_ms");
        object.remove("segment_epoch");
        fs::write(path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    }
    fs::write(stream.join("active.market-tape-v1"), []).unwrap();

    let (set, guard) = MarketTapeSet::open(rotating, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::Depth, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::Depth, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();
    assert!(generation > 1_000_000_000_000);
    let appended = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"after-legacy-restart".to_vec()),
        )
        .await
        .unwrap();
    let committed = reader.next_committed().await.unwrap().unwrap();
    assert_eq!(committed.identity.as_ref(), Some(&appended));
    reader.ack_consumed(&appended).unwrap();
    reader.flush_checkpoint().unwrap();
    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn rotated_manifest_records_the_generation_actually_durable_in_that_segment() {
    let root = temp_root("manifest-durable-generation");
    let mut rotating = settings(root.clone());
    rotating.segment_max_bytes = 1;
    let (set, guard) = MarketTapeSet::open(rotating, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::BookTicker, "BTCUSDT").unwrap();

    let first_generation = ingress.start_generation().await.unwrap();
    let first = ingress
        .append(
            first_generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"first-generation".to_vec()),
        )
        .await
        .unwrap();
    let committed = reader.next_committed().await.unwrap().unwrap();
    reader
        .ack_consumed(committed.identity.as_ref().unwrap())
        .unwrap();
    reader.flush_checkpoint().unwrap();
    ingress
        .end_generation(first_generation, "generation complete")
        .await
        .unwrap();

    let second_generation = ingress.start_generation().await.unwrap();
    assert!(second_generation > first_generation);
    let second = ingress
        .append(
            second_generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"second-generation".to_vec()),
        )
        .await
        .unwrap();
    let committed = reader.next_committed().await.unwrap().unwrap();
    reader
        .ack_consumed(committed.identity.as_ref().unwrap())
        .unwrap();
    reader.flush_checkpoint().unwrap();
    ingress
        .end_generation(second_generation, "done")
        .await
        .unwrap();
    guard.shutdown().await.unwrap();

    let closed = root.join("book_ticker/BTCUSDT/closed");
    let manifest = fs::read_dir(closed)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.ends_with(&format!(
                        "-{seq:020}.manifest.json",
                        seq = first.ingress_sequence
                    ))
                })
        })
        .map(|path| serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap())
        .find(|manifest| manifest["last_data_generation"].as_u64().is_some())
        .unwrap();
    assert_eq!(
        manifest["last_sequence"].as_u64(),
        Some(first.ingress_sequence)
    );
    assert_eq!(
        manifest["last_data_generation"].as_u64(),
        Some(first_generation)
    );
    assert_eq!(second.ingress_sequence, first.ingress_sequence + 1);

    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn rest_recovery_is_committed_then_consumed_through_the_same_ordered_tape() {
    let root = temp_root("rest-recovery");
    let (set, guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::AggTrade, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::AggTrade, "BTCUSDT").unwrap();
    let consumer = tokio::spawn(async move {
        let frame = reader.next_committed().await.unwrap().unwrap();
        assert_eq!(frame.source, Some(MarketFrameSourceV1::RestRecovery));
        assert_eq!(frame.payload, RawMarketPayload::Text(b"recovered".to_vec()));
        let identity = frame.identity.unwrap();
        reader.ack_consumed(&identity).unwrap();
        reader.flush_checkpoint().unwrap();
        identity
    });

    let identity = ingress
        .append_recovery_payloads(
            MarketFrameSourceV1::RestRecovery,
            vec![(Utc::now(), RawMarketPayload::Text(b"recovered".to_vec()))],
            "aggregate trade gap",
        )
        .await
        .unwrap()
        .unwrap();
    ingress
        .wait_consumed_at_least(identity.ingress_sequence)
        .await
        .unwrap();
    assert_eq!(consumer.await.unwrap(), identity);
    let health = set.health_snapshot();
    assert_eq!(health.streams[0].recoveries, 1);
    assert_eq!(health.streams[0].consumer_lag_frames, 0);

    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn invalid_limits_fail_closed() {
    let root = temp_root("settings");
    let mut invalid = settings(root);
    invalid.commit_interval = Duration::ZERO;
    assert!(MarketTapeSet::open(invalid, identity()).is_err());
}

#[test]
fn startup_refuses_to_delete_unexpired_data_when_budget_is_exhausted() {
    let root = temp_root("budget");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("protected.raw"), [1_u8, 2, 3, 4]).unwrap();
    let mut constrained = settings(root.clone());
    constrained.budget_bytes = 1;
    let error = match MarketTapeSet::open(constrained, identity()) {
        Ok(_) => panic!("budget exhaustion must fail closed"),
        Err(error) => error,
    };
    assert!(format!("{error:#}").contains("refusing to delete unexpired data"));
    assert!(root.join("protected.raw").exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
#[ignore = "read-only performance gate: set TRADING_MARKET_TAPE_RESTART_ROOT to a disposable archive clone"]
async fn production_sized_archive_opens_without_full_history_replay() {
    let root = PathBuf::from(
        std::env::var("TRADING_MARKET_TAPE_RESTART_ROOT")
            .expect("TRADING_MARKET_TAPE_RESTART_ROOT must point to a disposable archive clone"),
    );
    let mut tape_settings = settings(root);
    tape_settings.retention_days = 36_500;
    tape_settings.budget_bytes = u64::MAX;
    let started = std::time::Instant::now();
    let (set, guard) = MarketTapeSet::open(tape_settings, identity()).unwrap();
    for feed in MarketFeedKind::ALL {
        set.ingress(feed, "BTCUSDT")
            .unwrap_or_else(|error| panic!("failed to open {feed:?} ingress: {error:#}"));
        set.reader(feed, "BTCUSDT")
            .unwrap_or_else(|error| panic!("failed to open {feed:?} reader: {error:#}"));
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(30),
        "production-sized archive recovery took {elapsed:?}"
    );
    guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn retention_removes_only_expired_verified_closed_segments() {
    let root = temp_root("retention");
    let mut rotating = settings(root.clone());
    rotating.segment_max_bytes = 1;
    let (set, guard) = MarketTapeSet::open(rotating, identity()).unwrap();
    let ingress = set.ingress(MarketFeedKind::Futures, "BTCUSDT").unwrap();
    let mut reader = set.reader(MarketFeedKind::Futures, "BTCUSDT").unwrap();
    let generation = ingress.start_generation().await.unwrap();
    let frame_identity = ingress
        .append(
            generation,
            Utc::now(),
            MarketFrameSourceV1::WebSocket,
            RawMarketPayload::Text(b"rotate".to_vec()),
        )
        .await
        .unwrap();
    let frame = reader.next_committed().await.unwrap().unwrap();
    reader.ack_consumed(&frame_identity).unwrap();
    reader.flush_checkpoint().unwrap();
    assert_eq!(frame.identity.unwrap(), frame_identity);
    ingress.end_generation(generation, "done").await.unwrap();
    guard.shutdown().await.unwrap();

    let closed = root.join("futures/BTCUSDT/closed");
    let manifest_path = fs::read_dir(&closed)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".manifest.json"))
        })
        .unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let manifest_name = manifest_path.file_name().unwrap().to_string_lossy();
    let stem = manifest_name.strip_suffix(".manifest.json").unwrap();
    let expired_gzip = manifest_path.with_file_name(format!("{stem}.market-tape-v1.gz"));
    manifest["closed_at"] = serde_json::json!("2000-01-01T00:00:00Z");
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let (empty, empty_guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();
    drop(empty);
    empty_guard.shutdown().await.unwrap();
    assert!(!manifest_path.exists());
    assert!(!expired_gzip.exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit 500k-frame durability stress gate"]
async fn five_feeds_preserve_one_hundred_thousand_frames_each() {
    const FRAMES_PER_FEED: u64 = 100_000;
    let root = temp_root("five-feed-stress");
    let (set, guard) = MarketTapeSet::open(settings(root.clone()), identity()).unwrap();

    for feed in MarketFeedKind::ALL {
        let ingress = set.ingress(feed, "BTCUSDT").unwrap();
        let mut reader = set.reader(feed, "BTCUSDT").unwrap();
        let generation = ingress.start_generation().await.unwrap();
        let mut consumed = 0_u64;
        while consumed < FRAMES_PER_FEED {
            let batch_end = (consumed + 512).min(FRAMES_PER_FEED);
            let mut receipts = Vec::new();
            for sequence in consumed + 1..=batch_end {
                receipts.push(
                    ingress
                        .enqueue(
                            generation,
                            Utc::now(),
                            MarketFrameSourceV1::WebSocket,
                            RawMarketPayload::Binary(sequence.to_be_bytes().to_vec()),
                        )
                        .await
                        .unwrap(),
                );
            }
            for receipt in receipts {
                receipt.committed().await.unwrap();
            }
            while consumed < batch_end {
                let frame = reader.next_committed().await.unwrap().unwrap();
                let identity = frame.identity.as_ref().unwrap();
                consumed += 1;
                assert_eq!(identity.ingress_sequence, consumed);
                assert_eq!(
                    frame.payload,
                    RawMarketPayload::Binary(consumed.to_be_bytes().to_vec())
                );
                reader.ack_consumed(identity).unwrap();
            }
            reader.flush_checkpoint().unwrap();
        }
        ingress
            .end_generation(generation, "stress complete")
            .await
            .unwrap();
    }

    let health = set.health_snapshot();
    assert_eq!(health.streams.len(), 5);
    for stream in health.streams {
        assert_eq!(stream.received_sequence, FRAMES_PER_FEED);
        assert_eq!(stream.durable_sequence, FRAMES_PER_FEED);
        assert_eq!(stream.consumed_sequence, FRAMES_PER_FEED);
        assert_eq!(stream.consumer_lag_frames, 0);
        assert_eq!(stream.fatal_error, None);
    }
    guard.shutdown().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}
