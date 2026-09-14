use std::collections::BTreeMap;

use trading_infra::binance_rest_gateway::{
    CooldownReason, EnqueueResult, GatewayQueue, RateLimitState, RestRequestClass, RestRequestKey,
};

#[test]
fn canonical_key_sorts_query_and_ignores_input_order() {
    let left = RestRequestKey::new(
        "/fapi/v1/aggTrades",
        [("symbol", "BTCUSDT"), ("limit", "1000"), ("fromId", "42")],
    );
    let right = RestRequestKey::new(
        "/fapi/v1/aggTrades",
        [("fromId", "42"), ("symbol", "BTCUSDT"), ("limit", "1000")],
    );

    assert_eq!(left, right);
    assert_eq!(
        left.query(),
        &BTreeMap::from([
            ("fromId".to_string(), "42".to_string()),
            ("limit".to_string(), "1000".to_string()),
            ("symbol".to_string(), "BTCUSDT".to_string()),
        ])
    );
}

#[test]
fn request_classes_have_explicit_weight_and_priority() {
    assert!(
        RestRequestClass::AggTradeRecovery.priority() < RestRequestClass::OpenInterest.priority()
    );
    assert!(RestRequestClass::DepthResync.priority() < RestRequestClass::Kline.priority());
    assert_eq!(RestRequestClass::OpenInterest.weight(), 1);
    assert_eq!(RestRequestClass::AggTradeRecovery.weight(), 20);
}

#[test]
fn queue_coalesces_same_key_and_pops_high_priority_first() {
    let mut queue = GatewayQueue::default();
    let oi = RestRequestKey::new("/fapi/v1/openInterest", [("symbol", "BTCUSDT")]);
    let gap = RestRequestKey::new(
        "/fapi/v1/aggTrades",
        [("symbol", "BTCUSDT"), ("fromId", "42")],
    );

    assert_eq!(
        queue.enqueue(oi.clone(), RestRequestClass::OpenInterest),
        EnqueueResult::Queued
    );
    assert_eq!(
        queue.enqueue(oi.clone(), RestRequestClass::OpenInterest),
        EnqueueResult::Coalesced
    );
    assert_eq!(
        queue.enqueue(gap.clone(), RestRequestClass::AggTradeRecovery),
        EnqueueResult::Queued
    );
    assert_eq!(queue.pop_next().map(|item| item.key), Some(gap));
    assert_eq!(queue.pop_next().map(|item| item.key), Some(oi));
}

#[test]
fn cooldown_never_shortens_and_blocks_until_deadline() {
    let mut state = RateLimitState::default();
    state.observe_cooldown(10_000, 60_000, CooldownReason::Http418);
    state.observe_cooldown(20_000, 1_000, CooldownReason::Http429);

    assert_eq!(state.cooldown_until_ms(), Some(70_000));
    assert_eq!(state.cooldown_reason(), Some(CooldownReason::Http418));
    assert!(state.is_blocked(69_999));
    assert!(!state.is_blocked(70_000));
}

#[test]
fn weighted_budget_is_shared_and_resets_on_the_next_minute_window() {
    let mut state = RateLimitState::default();

    assert!(state.try_consume_weight(10_000, 20, 25));
    assert!(state.try_consume_weight(10_001, 5, 25));
    assert!(!state.try_consume_weight(10_002, 1, 25));
    assert_eq!(state.consumed_weight(), 25);
    assert_eq!(state.budget_window_started_ms(), Some(10_000));

    assert!(state.try_consume_weight(70_000, 20, 25));
    assert_eq!(state.consumed_weight(), 20);
    assert_eq!(state.budget_window_started_ms(), Some(70_000));
}

#[test]
fn fresh_reported_weight_survives_an_unrelated_local_window_reset() {
    let mut state = RateLimitState::default();
    assert!(state.try_consume_weight(0, 1, 1_000));
    state.observe_reported_weight(59_000, 995);

    assert!(!state.try_consume_weight(60_001, 20, 1_000));
    assert_eq!(state.reported_weight_1m(60_001), 995);

    assert!(state.try_consume_weight(119_000, 20, 1_000));
    assert_eq!(state.reported_weight_1m(119_000), 0);
}
