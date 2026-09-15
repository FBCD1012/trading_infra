use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use trading_infra::{
    binance_rest_gateway::SharedBinanceRestGateway,
    binance_rest_gateway_service::{BINANCE_REST_GATEWAY_PROTOCOL, BinanceRestGatewayService},
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--protocol")) {
        println!("{BINANCE_REST_GATEWAY_PROTOCOL}");
        return Ok(());
    }

    let shutdown_signals = ShutdownSignals::install()?;
    let observability = init_process_observability("binance-rest-gateway")?;
    let gateway_module = observability.module(ModuleDescriptor::new(
        "binance-rest-gateway",
        ObservabilityLayer::Infrastructure,
        BINANCE_REST_GATEWAY_PROTOCOL,
        ModuleKind::Gateway,
    ));

    let bind: SocketAddr = std::env::var("BINANCE_REST_GATEWAY_BIND")
        .unwrap_or_else(|_| "127.0.0.1:18787".to_string())
        .parse()?;
    anyhow::ensure!(
        bind.ip().is_loopback(),
        "gateway must bind to loopback only"
    );
    let futures_base = std::env::var("BINANCE_FUTURES_REST")
        .unwrap_or_else(|_| "https://fapi.binance.com".to_string());
    let spot_base = std::env::var("BINANCE_SPOT_REST")
        .unwrap_or_else(|_| "https://api.binance.com".to_string());
    let options_base = std::env::var("BINANCE_OPTIONS_REST")
        .unwrap_or_else(|_| "https://eapi.binance.com".to_string());
    let weight_limit_per_minute = std::env::var("BINANCE_REST_WEIGHT_LIMIT_PER_MINUTE")
        .unwrap_or_else(|_| "1200".to_string())
        .parse::<u32>()?;
    anyhow::ensure!(
        weight_limit_per_minute > 0,
        "REST weight limit must be positive"
    );
    let runtime_root = std::env::var("TRADING_RUNTIME_ROOT")
        .unwrap_or_else(|_| "/Users/dongqing/trading_system".to_string());
    let state_path = std::env::var("BINANCE_REST_GATEWAY_STATE_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(runtime_root).join("logs/binance_rest_gateway_state.json")
        });
    let proxy_url = std::env::var("BINANCE_REST_PROXY_URL")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let mut client_builder = reqwest::Client::builder();
    if let Some(proxy_url) = proxy_url.as_deref() {
        client_builder = client_builder.proxy(reqwest::Proxy::all(proxy_url)?);
    }
    let service = BinanceRestGatewayService::with_all_bases(
        Arc::new(SharedBinanceRestGateway::with_persistent_state(
            weight_limit_per_minute,
            Duration::from_secs(5),
            state_path,
        )),
        client_builder.build()?,
        futures_base,
        spot_base,
        options_base,
    );
    let listener = tokio::net::TcpListener::bind(bind).await?;
    gateway_module.health(HealthState::Healthy, format!("gateway listening on {bind}"));
    axum::serve(listener, service.router())
        .with_graceful_shutdown(shutdown_signals.wait())
        .await?;
    Ok(())
}

#[cfg(unix)]
struct ShutdownSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl ShutdownSignals {
    fn install() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};

        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    async fn wait(mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}

#[cfg(not(unix))]
struct ShutdownSignals;

#[cfg(not(unix))]
impl ShutdownSignals {
    fn install() -> std::io::Result<Self> {
        Ok(Self)
    }

    async fn wait(self) {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}
