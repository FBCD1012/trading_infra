use trading_infra::binance_options_rest::{
    BinanceOptionsRestClient, options_rate_limit_cooldown, parse_block_trade_rows,
    parse_exchange_info, parse_mark_rows, parse_open_interest_rows, parse_ticker_rows,
};

#[tokio::test]
async fn options_client_posts_through_the_local_gateway() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 8_192];
        let size = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..size]);
        assert!(request.starts_with("POST /v1/request "));
        assert!(request.contains("\"market\":\"options\""));
        assert!(request.contains("\"path\":\"/eapi/v1/exchangeInfo\""));
        assert!(request.contains("\"caller_id\":\"options-test\""));
        let body = r#"{"serverTime":1788212228814,"optionSymbols":[]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let client =
        BinanceOptionsRestClient::with_gateway_url(format!("http://{address}"), "options-test")
            .unwrap();
    let snapshot = client.fetch_exchange_info().await.unwrap();
    assert_eq!(snapshot.exchange_time_ms, 1788212228814);
    server.await.unwrap();
}

#[test]
fn rate_limit_cooldown_honors_retry_after_and_protects_418_bans() {
    assert_eq!(
        options_rate_limit_cooldown(429, Some("3")),
        Some(std::time::Duration::from_secs(3))
    );
    assert_eq!(
        options_rate_limit_cooldown(418, None),
        Some(std::time::Duration::from_secs(300))
    );
    assert_eq!(options_rate_limit_cooldown(500, None), None);
}

#[test]
fn parses_only_btc_block_trades_without_losing_exchange_fields() {
    let rows = parse_block_trade_rows(
        r#"[
          {"id":112589990684267900,"tradeId":389,"symbol":"BTC-260925-80000-C",
           "price":"1025.5","qty":"-2.25","quoteQty":"-2307.375","side":-1,
           "time":1788331620123},
          {"id":112589990684267901,"tradeId":390,"symbol":"ETH-260925-8000-C",
           "price":"12","qty":"1","quoteQty":"12","side":1,
           "time":1788331620124}
        ]"#,
        1788331620200,
    )
    .unwrap();

    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.id, 112589990684267900);
    assert_eq!(row.trade_id, 389);
    assert_eq!(row.symbol, "BTC-260925-80000-C");
    assert_eq!(row.price, 1025.5);
    assert_eq!(row.quantity, -2.25);
    assert_eq!(row.quote_quantity, -2307.375);
    assert_eq!(row.side, -1);
    assert_eq!(row.trade_time_ms, 1788331620123);
    assert_eq!(row.received_time_ms, 1788331620200);
}

#[test]
fn parses_only_trading_btc_option_contracts() {
    let json = r#"{
      "serverTime": 1788212228814,
      "optionSymbols": [
        {"symbol":"BTC-260925-145000-C","expiryDate":1790323200000,
         "strikePrice":"145000.000","side":"CALL","underlying":"BTCUSDT",
         "quoteAsset":"USDT","status":"TRADING","contractType":"CRYPTO_OPTIONS",
         "underlyingType":"CRYPTO"},
        {"symbol":"ETH-260925-10000-P","expiryDate":1790323200000,
         "strikePrice":"10000","side":"PUT","underlying":"ETHUSDT",
         "quoteAsset":"USDT","status":"TRADING"},
        {"symbol":"BTC-OLD-1-P","expiryDate":1790323200000,
         "strikePrice":"1","side":"PUT","underlying":"BTCUSDT",
         "quoteAsset":"USDT","status":"EXPIRED"}
      ]
    }"#;

    let snapshot = parse_exchange_info(json).unwrap();
    assert_eq!(snapshot.exchange_time_ms, 1788212228814);
    assert_eq!(snapshot.contracts.len(), 1);
    assert_eq!(snapshot.contracts[0].symbol, "BTC-260925-145000-C");
    assert_eq!(snapshot.contracts[0].option_side, "CALL");
}

#[test]
fn parses_open_interest_and_preserves_zero() {
    let rows = parse_open_interest_rows(
        r#"[{"symbol":"BTC-260925-73000-C","sumOpenInterest":"0.0",
        "sumOpenInterestUsd":"0.000000000","timestamp":"1788331620000"}]"#,
    )
    .unwrap();
    assert_eq!(rows[0].open_interest, 0.0);
    assert_eq!(rows[0].open_interest_usd, Some(0.0));
    assert_eq!(rows[0].observed_at_ms, 1788331620000);
}

#[test]
fn invalid_mark_sentinels_are_missing_not_numeric_facts() {
    let rows = parse_mark_rows(
        r#"[{"symbol":"BTC-260925-145000-C","markPrice":"3.349",
        "bidIV":"-1.0","askIV":"0.97416341","markIV":"0.767",
        "delta":"0.0008599","theta":"-1.25381332","gamma":"0.00000015",
        "vega":"0.57124138","riskFreeInterest":"0.0466"}]"#,
        1788212229000,
    )
    .unwrap();

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].bid_iv, None);
    assert_eq!(rows[0].mark_price, Some(3.349));
    assert_eq!(rows[0].mark_iv, Some(0.767));
}

#[test]
fn zero_sided_ticker_quote_is_missing() {
    let rows = parse_ticker_rows(
        r#"[{"symbol":"BTC-260925-145000-C","bidPrice":"0","askPrice":"45",
        "lastPrice":"5","lastQty":"30","volume":"30","amount":"150",
        "tradeCount":1,"closeTime":1788212228814,"exercisePrice":"77549.74"}]"#,
    )
    .unwrap();

    assert_eq!(rows[0].bid_price, None);
    assert_eq!(rows[0].ask_price, Some(45.0));
    assert_eq!(rows[0].underlying_price, Some(77549.74));
}

#[test]
fn ticker_without_any_trade_has_unknown_exchange_time() {
    let rows =
        parse_ticker_rows(r#"[{"symbol":"BTC-260925-145000-P","bidPrice":"0","askPrice":"0"}]"#)
            .unwrap();
    assert_eq!(rows[0].observed_at_ms, 0);
    assert_eq!(rows[0].bid_price, None);
    assert_eq!(rows[0].ask_price, None);
}
