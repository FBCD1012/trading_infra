use trading_system::strategy::liquidity_link::StrategyLiquidityLink;

#[tokio::test]
async fn disabled_liquidity_link_returns_no_snapshot() {
    let link = StrategyLiquidityLink::disabled();

    let snapshot = link
        .latest_snapshot()
        .await
        .expect("disabled link is valid");

    assert!(snapshot.is_none());
}

#[test]
fn http_liquidity_link_exposes_configured_endpoint() {
    let link = StrategyLiquidityLink::http("http://127.0.0.1:8787/v1/liquidity/snapshot");

    assert_eq!(
        link.endpoint(),
        Some("http://127.0.0.1:8787/v1/liquidity/snapshot")
    );
    assert_eq!(
        link.events_endpoint().as_deref(),
        Some("http://127.0.0.1:8787/v1/liquidity/events")
    );
}
