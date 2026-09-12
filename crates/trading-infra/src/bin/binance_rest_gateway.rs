use std::{net::SocketAddr, sync::Arc};

use trading_infra::{
    binance_rest_gateway::SharedBinanceRestGateway,
    binance_rest_gateway_service::BinanceRestGatewayService,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bind: SocketAddr = std::env::var("BINANCE_REST_GATEWAY_BIND")
        .unwrap_or_else(|_| "127.0.0.1:18787".to_string())
        .parse()?;
    anyhow::ensure!(
        bind.ip().is_loopback(),
        "gateway must bind to loopback only"
    );
    let futures_base = std::env::var("BINANCE_FUTURES_REST")
        .unwrap_or_else(|_| "https://fapi.binance.com".to_string());
    let weight_limit_per_minute = std::env::var("BINANCE_REST_WEIGHT_LIMIT_PER_MINUTE")
        .unwrap_or_else(|_| "1200".to_string())
        .parse::<u32>()?;
    anyhow::ensure!(
        weight_limit_per_minute > 0,
        "REST weight limit must be positive"
    );
    let service = BinanceRestGatewayService::new(
        Arc::new(SharedBinanceRestGateway::with_weight_limit_per_minute(
            weight_limit_per_minute,
        )),
        reqwest::Client::builder().build()?,
        futures_base,
    );
    let listener = tokio::net::TcpListener::bind(bind).await?;
    axum::serve(listener, service.router()).await?;
    Ok(())
}
