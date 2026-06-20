use crate::liquidity::service::contracts::LiquidityApiSnapshotV1;
use std::time::Duration;

const DEFAULT_LIQUIDITY_LINK_TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Clone)]
pub struct StrategyLiquidityLink {
    endpoint: Option<String>,
    client: reqwest::Client,
}

impl StrategyLiquidityLink {
    pub fn disabled() -> Self {
        Self {
            endpoint: None,
            client: liquidity_link_client(),
        }
    }

    pub fn http(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: Some(endpoint.into()),
            client: liquidity_link_client(),
        }
    }

    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    pub fn events_endpoint(&self) -> Option<String> {
        self.endpoint.as_ref().map(|endpoint| {
            if endpoint.ends_with("/snapshot") {
                endpoint.trim_end_matches("/snapshot").to_string() + "/events"
            } else {
                endpoint.to_string()
            }
        })
    }

    pub async fn latest_snapshot(&self) -> anyhow::Result<Option<LiquidityApiSnapshotV1>> {
        let Some(endpoint) = &self.endpoint else {
            return Ok(None);
        };
        let snapshot = self
            .client
            .get(endpoint)
            .send()
            .await?
            .error_for_status()?
            .json::<LiquidityApiSnapshotV1>()
            .await?;
        Ok(Some(snapshot))
    }
}

fn liquidity_link_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(DEFAULT_LIQUIDITY_LINK_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}
