use super::helpers::*;

#[test]
fn estimated_liquidation_map_is_attached_to_both_monitor_contracts() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    app.oi_points.push(OiPoint {
        ts: now.timestamp_millis(),
        open_interest: 80_000.0,
    });
    app.funding_points.push(FundingPoint {
        ts: now.timestamp_millis(),
        funding_rate: 0.0001,
    });
    let mut features = FeatureSnapshot::default();
    features.ts = now.timestamp_millis();
    features.kline_structure.ready = true;
    features.kline_structure.range_low_35 = Some(59_500.0);
    features.kline_structure.mid_35 = Some(60_000.0);
    features.kline_structure.range_high_35 = Some(60_500.0);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(60_000.0);

    app.attach_estimated_liquidation_map(&features, &mut snapshot);

    let top_level = snapshot
        .snapshot
        .monitor
        .as_ref()
        .and_then(|monitor| monitor.estimated_liquidation_map.as_ref())
        .expect("top-level monitor map");
    let nested = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_ref()
        .and_then(|monitor| monitor.estimated_liquidation_map.as_ref())
        .expect("liquidity-map monitor map");
    assert!(top_level.ready);
    assert_eq!(top_level, nested);
    assert!(
        top_level
            .bands
            .iter()
            .any(|band| { band.price_high < 60_000.0 && band.long_liquidation_usdt > 0.0 })
    );
    assert!(
        top_level
            .bands
            .iter()
            .any(|band| { band.price_low > 60_000.0 && band.short_liquidation_usdt > 0.0 })
    );
}

#[test]
fn estimated_liquidation_map_display_shows_strongest_band_on_each_side() {
    let map = crate::liquidation_map::estimate_liquidation_map(
        &crate::liquidation_map::LiquidationMapInput {
            generated_at_ms: 1_000,
            current_price: 60_000.0,
            open_interest_base: 80_000.0,
            oi_age_ms: Some(100),
            funding_rate: Some(0.0001),
            basis_rate: 0.0,
            oi_change: 0.01,
            window_return: 0.002,
            cvd_trend: Some(crate::types::CvdTrend::Up),
            depth_pressure: Some(DepthPressure::BuyStrengthening),
            anchors: vec![
                crate::liquidation_map::EntryPriceAnchor::new(59_900.0, 0.5, "test_low"),
                crate::liquidation_map::EntryPriceAnchor::new(60_100.0, 0.5, "test_high"),
            ],
            band_size_bps: 10.0,
        },
    );

    let text = format_estimated_liquidation_map_compact(&map);

    assert!(text.contains("未来清算估算=置信度High"));
    assert!(text.contains("下方多头"));
    assert!(text.contains("上方空头"));
    assert!(text.contains("≈"));
}

#[test]
fn stable_liquidation_display_shows_raw_to_ema_amount_range() {
    let previous = estimated_map_at(60_000.0, 80_000.0);
    let mut raw = estimated_map_at(60_000.0, 160_000.0);
    raw.generated_at_ms += 500;
    let stable =
        crate::liquidation_map::stabilize_liquidation_map(Some(&previous), &raw, 500, 30_000);

    let text = format_estimated_liquidation_map_compact(&stable);

    assert!(text.contains("稳定"));
    assert!(text.contains('~'));
    assert!(text.contains("下方多头"));
    assert!(text.contains("上方空头"));
}

#[test]
fn stable_retail_crowding_waits_for_twenty_seconds() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 50, 78);
    let mut tracker = RetailCrowdingDisplayTracker::default();

    assert!(tracker.observe(&snapshot, 60_000.0, now).is_none());
    assert!(
        tracker
            .observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(19))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(20)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));
}

#[test]
fn stable_retail_crowding_rejects_small_score_lead() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 62, 68);
    let mut tracker = RetailCrowdingDisplayTracker::default();

    assert!(tracker.observe(&snapshot, 60_000.0, now).is_none());
    assert!(
        tracker
            .observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(30))
            .is_none()
    );
    assert!(tracker.stable().is_none());
}

#[test]
fn stable_retail_crowding_ignores_score_noise_but_emits_bucket_move() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let initial = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&initial, 60_000.0, now);
    assert!(matches!(
        tracker.observe(&initial, 60_000.0, now + chrono::Duration::seconds(20)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));

    let noisy = retail_crowding_snapshot(RetailCrowdingSide::Short, 48, 84);
    assert!(
        tracker
            .observe(&noisy, 60_000.0, now + chrono::Duration::seconds(21))
            .is_none()
    );

    let mut moved = noisy;
    let zone = moved.short.entry_zone.as_mut().unwrap();
    zone.price_low += 50.0;
    zone.price_high += 50.0;
    assert!(matches!(
        tracker.observe(&moved, 60_000.0, now + chrono::Duration::seconds(22)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));
}

#[test]
fn stable_retail_crowding_requires_persistent_direction_reversal() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let short = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let long = retail_crowding_snapshot(RetailCrowdingSide::Long, 82, 50);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&short, 60_000.0, now);
    tracker.observe(&short, 60_000.0, now + chrono::Duration::seconds(20));

    assert!(
        tracker
            .observe(&long, 60_000.0, now + chrono::Duration::seconds(21))
            .is_none()
    );
    assert!(
        tracker
            .observe(&long, 60_000.0, now + chrono::Duration::seconds(30))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&long, 60_000.0, now + chrono::Duration::seconds(31)),
        Some(RetailCrowdingDisplayEvent::Invalid { .. })
    ));
    assert!(
        tracker
            .observe(&long, 60_000.0, now + chrono::Duration::seconds(40))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&long, 60_000.0, now + chrono::Duration::seconds(41)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));
}

#[test]
fn stable_retail_crowding_invalidates_when_advantage_disappears() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let short = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let balanced = retail_crowding_snapshot(RetailCrowdingSide::Balanced, 66, 70);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&short, 60_000.0, now);
    tracker.observe(&short, 60_000.0, now + chrono::Duration::seconds(20));

    assert!(
        tracker
            .observe(&balanced, 60_000.0, now + chrono::Duration::seconds(21))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&balanced, 60_000.0, now + chrono::Duration::seconds(31)),
        Some(RetailCrowdingDisplayEvent::Invalid { .. })
    ));
    assert!(tracker.stable().is_none());
}

#[test]
fn stable_retail_crowding_invalidates_once_on_price_shock() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&snapshot, 60_000.0, now);
    tracker.observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(20));

    assert!(matches!(
        tracker.observe(&snapshot, 60_220.0, now + chrono::Duration::seconds(21)),
        Some(RetailCrowdingDisplayEvent::Shock { .. })
    ));
    assert!(tracker.stable().is_none());
    assert!(
        tracker
            .observe(&snapshot, 60_220.0, now + chrono::Duration::seconds(22))
            .is_none()
    );
}

#[test]
fn stable_retail_crowding_display_is_one_line_and_directional() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 49, 20).unwrap();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let event = RetailCrowdingDisplayEvent::Stable {
        snapshot,
        stable_since: now - chrono::Duration::seconds(24),
    };

    let text = format_retail_crowding_event_compact(&event, now);
    let local_time = now.with_timezone(&chrono::Local).format("%H:%M");

    assert_eq!(text.lines().count(), 1);
    assert!(text.contains(&format!("[拥挤] {local_time}")));
    assert!(text.contains("空78 > 多45"));
    assert!(text.contains("空入≈60225"));
    assert!(text.contains("上清≈61525"));
    assert!(text.contains("稳定24s"));
}

#[test]
fn retail_crowding_shock_display_is_one_line() {
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 50, 0).unwrap();
    let event = RetailCrowdingDisplayEvent::Shock { at: now };

    let text = format_retail_crowding_event_compact(&event, now);
    let local_time = now.with_timezone(&chrono::Local).format("%H:%M");

    assert_eq!(
        text,
        format!("[拥挤] {local_time} | 瞬时冲击，原状态暂停参考")
    );
}

#[test]
fn retail_crowding_invalid_display_is_one_line() {
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 50, 0).unwrap();
    let event = RetailCrowdingDisplayEvent::Invalid { at: now };

    let text = format_retail_crowding_event_compact(&event, now);
    let local_time = now.with_timezone(&chrono::Local).format("%H:%M");

    assert_eq!(
        text,
        format!("[拥挤] {local_time} | 多空优势消失，暂停参考")
    );
}

#[test]
fn stable_retail_crowding_heartbeat_uses_same_compact_line() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 49, 20).unwrap();
    let stable = retail_crowding::StableRetailCrowding {
        snapshot: retail_crowding_snapshot(RetailCrowdingSide::Long, 82, 50),
        since: now - chrono::Duration::seconds(30),
    };

    let text = format_stable_retail_crowding_compact(&stable, now);

    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("多82 > 空50"));
    assert!(text.contains("多入≈59825"));
    assert!(text.contains("下清≈58525"));
    assert!(text.contains("稳定30s"));
}

#[test]
fn stable_retail_crowding_can_update_silently_for_heartbeat_only() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 49, 0).unwrap();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Long, 82, 50);
    let mut tracker = RetailCrowdingDisplayTracker::default();

    tracker.observe_silently(&snapshot, 60_000.0, now);
    tracker.observe_silently(&snapshot, 60_002.0, now + chrono::Duration::seconds(21));

    assert!(tracker.stable().is_some());
    let text = format_stable_retail_crowding_compact(
        tracker.stable().expect("stable crowding"),
        now + chrono::Duration::seconds(60),
    );
    let local_time = (now + chrono::Duration::seconds(60))
        .with_timezone(&chrono::Local)
        .format("%H:%M");
    assert!(text.contains(&format!("[拥挤] {local_time}")));
    assert!(text.contains("多82 > 空50"));
}

#[test]
fn realtime_liquidity_refresh_caches_estimated_map_without_alpha_hit() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    app.oi_points.push(OiPoint {
        ts: now.timestamp_millis(),
        open_interest: 80_000.0,
    });
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(60_000.0);

    app.refresh_estimated_liquidation_map(&FeatureSnapshot::default(), &mut snapshot);

    assert!(
        app.latest_estimated_liquidation_map
            .as_ref()
            .is_some_and(|map| map.ready)
    );
    assert!(
        app.latest_estimated_liquidation_map
            .as_ref()
            .is_some_and(|map| map.stabilized && !map.raw_bands.is_empty())
    );
    assert!(app.latest_retail_crowding.is_some());
    assert!(
        snapshot
            .snapshot
            .monitor
            .as_ref()
            .and_then(|monitor| monitor.retail_crowding.as_ref())
            .is_some()
    );
}

#[test]
fn heartbeat_does_not_duplicate_estimated_liquidation_bands() {
    let config = Config::default();
    let now = Utc::now();
    let live_window = live_window_at(60_000.0);
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: false,
        ws_reconnecting: false,
    };
    let map = estimated_map_at(60_000.0, 80_000.0);

    let text = format_strategy_heartbeat_cn(
        &config,
        &live_window,
        &health,
        now,
        None,
        Some(&map),
        None,
        None,
    );

    assert!(!text.contains("清算估算"));
    assert!(!text.contains("下方多头"));
    assert!(!text.contains("上方空头"));
}

#[test]
fn dominant_liquidation_zone_switches_only_after_sustained_lead() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    let mut map = estimated_map_at(60_000.0, 80_000.0);
    let mut long_indices = map
        .bands
        .iter()
        .enumerate()
        .filter(|(_, band)| band.price_high <= map.current_price)
        .map(|(index, _)| index)
        .take(2)
        .collect::<Vec<_>>();
    assert_eq!(long_indices.len(), 2);
    let incumbent_index = long_indices.remove(0);
    let challenger_index = long_indices.remove(0);
    for band in &mut map.bands {
        band.long_liquidation_usdt = 1.0;
        band.total_liquidation_usdt = band.long_liquidation_usdt + band.short_liquidation_usdt;
    }
    map.bands[incumbent_index].long_liquidation_usdt = 100.0;
    map.bands[incumbent_index].total_liquidation_usdt = 100.0;
    map.bands[challenger_index].long_liquidation_usdt = 90.0;
    map.bands[challenger_index].total_liquidation_usdt = 90.0;
    let incumbent_price = map.bands[incumbent_index].price_low;
    let challenger_price = map.bands[challenger_index].price_low;

    app.apply_liquidation_zone_hysteresis(&mut map, now);
    assert_eq!(map.selected_long_price_low, Some(incumbent_price));

    map.bands[challenger_index].long_liquidation_usdt = 120.0;
    map.bands[challenger_index].total_liquidation_usdt = 120.0;
    app.apply_liquidation_zone_hysteresis(&mut map, now + chrono::Duration::seconds(5));
    assert_eq!(map.selected_long_price_low, Some(incumbent_price));

    app.apply_liquidation_zone_hysteresis(&mut map, now + chrono::Duration::seconds(16));
    assert_eq!(map.selected_long_price_low, Some(challenger_price));
}

#[test]
fn dominant_liquidation_zone_drops_incumbent_after_price_crosses_it() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    let mut map = estimated_map_at(60_000.0, 80_000.0);
    let long_indices = map
        .bands
        .iter()
        .enumerate()
        .filter(|(_, band)| band.price_high <= map.current_price)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let incumbent_index = *long_indices.last().expect("nearby long band");
    let replacement_index = long_indices[0];
    for band in &mut map.bands {
        band.long_liquidation_usdt = 1.0;
        band.total_liquidation_usdt = 1.0 + band.short_liquidation_usdt;
    }
    map.bands[incumbent_index].long_liquidation_usdt = 100.0;
    map.bands[incumbent_index].total_liquidation_usdt = 100.0;
    map.bands[replacement_index].long_liquidation_usdt = 90.0;
    map.bands[replacement_index].total_liquidation_usdt = 90.0;
    let incumbent_price = map.bands[incumbent_index].price_low;
    let replacement_price = map.bands[replacement_index].price_low;

    app.apply_liquidation_zone_hysteresis(&mut map, now);
    assert_eq!(map.selected_long_price_low, Some(incumbent_price));

    map.current_price = (incumbent_price + map.bands[replacement_index].price_high) * 0.5;
    app.apply_liquidation_zone_hysteresis(&mut map, now + chrono::Duration::seconds(1));
    assert_eq!(map.selected_long_price_low, Some(replacement_price));
}
