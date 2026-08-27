use crate::liquidity::service::contracts::LiquidityApiSnapshotV1;
use std::time::Duration;
use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;

const DEFAULT_LIQUIDITY_LINK_TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Clone)]
pub struct StrategyLiquidityLink {
    endpoint: Option<String>,
    wall_v2_endpoint: Option<String>,
    client: reqwest::Client,
}

impl StrategyLiquidityLink {
    pub fn disabled() -> Self {
        Self {
            endpoint: None,
            wall_v2_endpoint: None,
            client: liquidity_link_client(),
        }
    }

    pub fn http(endpoint: impl Into<String>) -> Self {
        let endpoint = endpoint.into();
        let wall_v2_endpoint = endpoint
            .contains("/v1/liquidity/snapshot")
            .then(|| endpoint.replacen("/v1/liquidity/snapshot", "/v2/liquidity/snapshot", 1));
        Self {
            endpoint: Some(endpoint),
            wall_v2_endpoint,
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

    pub fn wall_v2_endpoint(&self) -> Option<&str> {
        self.wall_v2_endpoint.as_deref()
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

    pub async fn latest_wall_v2_snapshot(&self) -> anyhow::Result<Option<LiquidityApiSnapshotV2>> {
        let Some(endpoint) = &self.wall_v2_endpoint else {
            return Ok(None);
        };
        let snapshot = self
            .client
            .get(endpoint)
            .send()
            .await?
            .error_for_status()?
            .json::<LiquidityApiSnapshotV2>()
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

#[cfg(test)]
mod tests {
    use super::StrategyLiquidityLink;

    #[test]
    fn v1_strategy_endpoint_derives_v2_wall_snapshot_endpoint() {
        let link = StrategyLiquidityLink::http("http://127.0.0.1:8787/v1/liquidity/snapshot");

        assert_eq!(
            link.wall_v2_endpoint(),
            Some("http://127.0.0.1:8787/v2/liquidity/snapshot")
        );
    }
}
