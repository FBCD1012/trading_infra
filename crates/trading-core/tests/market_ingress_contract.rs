use chrono::{TimeZone, Utc};
use trading_core::market_ingress::{
    DurableMarketFrame, MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1,
};

#[test]
fn durable_market_frame_round_trips_with_stable_identity() {
    let received_at = Utc.timestamp_millis_opt(1_790_000_000_123).unwrap();
    let durable_at = Utc.timestamp_millis_opt(1_790_000_000_128).unwrap();
    let frame = DurableMarketFrame {
        identity: MarketFrameIdentityV1::new(
            MarketFeedKind::BookTicker,
            "BTCUSDT",
            42,
            7,
            received_at,
        )
        .unwrap(),
        durable_at,
        source: MarketFrameSourceV1::WebSocket,
        event: serde_json::json!({"bid": "100000.0", "ask": "100000.1"}),
    };

    let json = serde_json::to_value(&frame).unwrap();
    assert_eq!(
        json["identity"]["schema_version"],
        "market_frame_identity.v1"
    );
    assert_eq!(json["identity"]["feed"], "book_ticker");
    assert_eq!(json["identity"]["symbol"], "BTCUSDT");
    assert_eq!(json["identity"]["ingress_sequence"], 42);
    assert_eq!(json["identity"]["connection_generation"], 7);
    assert_eq!(json["source"], "websocket");

    let decoded: DurableMarketFrame<serde_json::Value> = serde_json::from_value(json).unwrap();
    assert_eq!(decoded, frame);
}

#[test]
fn market_frame_identity_rejects_empty_symbol_and_zero_sequences() {
    let now = Utc::now();
    assert!(MarketFrameIdentityV1::new(MarketFeedKind::Depth, "", 1, 1, now).is_err());
    assert!(MarketFrameIdentityV1::new(MarketFeedKind::Depth, "BTCUSDT", 0, 1, now).is_err());
    assert!(MarketFrameIdentityV1::new(MarketFeedKind::Depth, "BTCUSDT", 1, 0, now).is_err());
}

#[test]
fn every_feed_has_a_stable_wire_name() {
    let cases = [
        (MarketFeedKind::Futures, "\"futures\""),
        (MarketFeedKind::Depth, "\"depth\""),
        (MarketFeedKind::AggTrade, "\"agg_trade\""),
        (MarketFeedKind::BookTicker, "\"book_ticker\""),
        (MarketFeedKind::Liquidation, "\"liquidation\""),
    ];
    for (feed, expected) in cases {
        assert_eq!(serde_json::to_string(&feed).unwrap(), expected);
    }
}
