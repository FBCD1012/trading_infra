use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct GammaEvent {
    slug: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    closed: bool,
    #[serde(default, rename = "startTime")]
    start_time: String,
    #[serde(default, rename = "endDate")]
    end_date: String,
    #[serde(default)]
    markets: Vec<GammaMarket>,
}

#[derive(Debug, Deserialize)]
pub(super) struct GammaMarket {
    outcomes: String,
    #[serde(rename = "clobTokenIds")]
    clob_token_ids: String,
    #[serde(default, rename = "eventStartTime")]
    event_start_time: String,
    #[serde(default, rename = "endDate")]
    end_date: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct GammaTargetSearchResponse {
    #[serde(default)]
    events: Vec<GammaTargetEvent>,
}

#[derive(Debug, Deserialize)]
pub(super) struct GammaTargetEvent {
    #[serde(default)]
    slug: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    closed: bool,
    #[serde(default)]
    markets: Vec<GammaTargetMarket>,
}

#[derive(Debug, Deserialize)]
pub(super) struct GammaTargetMarket {
    #[serde(default)]
    question: String,
    #[serde(default, rename = "conditionId")]
    condition_id: String,
    #[serde(default)]
    outcomes: String,
    #[serde(default, rename = "clobTokenIds")]
    clob_token_ids: String,
    #[serde(default, rename = "startDate")]
    start_date: String,
    #[serde(default, rename = "endDate")]
    end_date: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    closed: bool,
}

pub(super) fn discovery_slugs(
    event_slug_prefix: &str,
    contract_horizon_secs: u64,
    now_secs: i64,
) -> Vec<String> {
    if event_slug_prefix.trim().is_empty() || contract_horizon_secs == 0 {
        return Vec::new();
    }
    let horizon = i64::try_from(contract_horizon_secs).unwrap_or(i64::MAX);
    let current_start = now_secs.div_euclid(horizon).saturating_mul(horizon);
    [current_start, current_start.saturating_add(horizon)]
        .into_iter()
        .map(|start| format!("{}-{start}", event_slug_prefix.trim()))
        .collect()
}

pub(super) fn parse_gamma_event_assets(
    raw: &str,
    contract_horizon_secs: u64,
) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let event: GammaEvent = serde_json::from_str(raw).context("invalid Gamma event JSON")?;
    anyhow::ensure!(event.active && !event.closed, "Gamma event is not active");
    let market = event.markets.first().context("Gamma event has no market")?;
    let outcomes: Vec<String> =
        serde_json::from_str(&market.outcomes).context("invalid Gamma outcomes")?;
    let token_ids: Vec<String> =
        serde_json::from_str(&market.clob_token_ids).context("invalid Gamma token ids")?;
    anyhow::ensure!(
        outcomes.len() == token_ids.len(),
        "Gamma outcomes/token count mismatch"
    );
    let start_time = if market.event_start_time.trim().is_empty() {
        event.start_time.as_str()
    } else {
        market.event_start_time.as_str()
    };
    let end_time = if market.end_date.trim().is_empty() {
        event.end_date.as_str()
    } else {
        market.end_date.as_str()
    };
    let contract_start_time_ms = parse_rfc3339_ms(start_time)?;
    let contract_end_time_ms = parse_rfc3339_ms(end_time)?;
    let expected_horizon_ms = i64::try_from(contract_horizon_secs)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000);
    let actual_horizon_ms = contract_end_time_ms.saturating_sub(contract_start_time_ms);
    anyhow::ensure!(
        actual_horizon_ms.saturating_sub(expected_horizon_ms).abs() <= 1_000,
        "Gamma contract horizon mismatch: expected {expected_horizon_ms}ms, got {actual_horizon_ms}ms"
    );

    outcomes
        .into_iter()
        .zip(token_ids)
        .map(|(outcome, asset_id)| {
            let supports_direction = match outcome.as_str() {
                "Up" => crate::config::PolymarketSignalDirection::Long,
                "Down" => crate::config::PolymarketSignalDirection::Short,
                _ => anyhow::bail!("unsupported Gamma outcome {outcome}"),
            };
            Ok(PolymarketAssetConfig {
                asset_id,
                label: format!("{}:{outcome}", event.slug),
                market_key: event.slug.clone(),
                question: event.slug.clone(),
                outcome_label: outcome,
                contract_kind: crate::config::PolymarketContractKind::Directional,
                target_price: None,
                supports_direction: Some(supports_direction),
                contract_horizon_secs: Some(contract_horizon_secs),
                contract_start_time_ms: Some(contract_start_time_ms),
                contract_end_time_ms: Some(contract_end_time_ms),
            })
        })
        .collect()
}

pub(super) fn parse_gamma_target_search(raw: &str) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let response: GammaTargetSearchResponse =
        serde_json::from_str(raw).context("invalid Gamma target search JSON")?;
    let mut assets = Vec::new();
    for event in response
        .events
        .into_iter()
        .filter(|event| event.active && !event.closed)
    {
        for market in event
            .markets
            .into_iter()
            .filter(|market| market.active && !market.closed)
        {
            let Some(contract_kind) = classify_target_contract(&market.question) else {
                continue;
            };
            let Some(target_price) = extract_target_price(&market.question) else {
                continue;
            };
            let outcomes: Vec<String> = match serde_json::from_str(&market.outcomes) {
                Ok(outcomes) => outcomes,
                Err(_) => continue,
            };
            let token_ids: Vec<String> = match serde_json::from_str(&market.clob_token_ids) {
                Ok(token_ids) => token_ids,
                Err(_) => continue,
            };
            if outcomes.len() != 2
                || token_ids.len() != 2
                || !outcomes
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case("yes"))
                || !outcomes
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case("no"))
            {
                continue;
            }
            let Ok(contract_end_time_ms) = parse_rfc3339_ms(&market.end_date) else {
                continue;
            };
            let contract_start_time_ms = (!market.start_date.trim().is_empty())
                .then(|| parse_rfc3339_ms(&market.start_date).ok())
                .flatten();
            let contract_horizon_secs = contract_start_time_ms
                .map(|start| contract_end_time_ms.saturating_sub(start).max(0) as u64 / 1_000);
            let market_key = if market.condition_id.trim().is_empty() {
                event.slug.clone()
            } else {
                market.condition_id.clone()
            };
            for (outcome, asset_id) in outcomes.into_iter().zip(token_ids) {
                assets.push(PolymarketAssetConfig {
                    asset_id,
                    label: format!("{}:{}:{outcome}", event.slug, market.question),
                    market_key: market_key.clone(),
                    question: market.question.clone(),
                    outcome_label: outcome,
                    contract_kind,
                    target_price: Some(target_price),
                    supports_direction: None,
                    contract_horizon_secs,
                    contract_start_time_ms,
                    contract_end_time_ms: Some(contract_end_time_ms),
                });
            }
        }
    }
    Ok(assets)
}

pub(super) fn classify_target_contract(
    question: &str,
) -> Option<crate::config::PolymarketContractKind> {
    let normalized = question.to_ascii_lowercase();
    if !(normalized.contains("bitcoin") || normalized.contains("btc")) {
        return None;
    }
    if ["reach", "hit", "touch"]
        .iter()
        .any(|keyword| normalized.contains(keyword))
    {
        return Some(crate::config::PolymarketContractKind::Touch);
    }
    if ["above", "higher than", "over"]
        .iter()
        .any(|keyword| normalized.contains(keyword))
    {
        return Some(crate::config::PolymarketContractKind::TerminalAbove);
    }
    if ["below", "lower than", "under"]
        .iter()
        .any(|keyword| normalized.contains(keyword))
    {
        return Some(crate::config::PolymarketContractKind::TerminalBelow);
    }
    None
}

pub(super) fn extract_target_price(question: &str) -> Option<f64> {
    let start = question.find('$')? + 1;
    let raw = question[start..]
        .chars()
        .take_while(|character| {
            character.is_ascii_digit() || matches!(character, ',' | '.' | 'k' | 'K')
        })
        .collect::<String>();
    if raw.is_empty() {
        return None;
    }
    let has_thousands_suffix = raw.ends_with(['k', 'K']);
    let normalized = raw.trim_end_matches(['k', 'K']).replace(',', "");
    let value = normalized.parse::<f64>().ok()?;
    let value = if has_thousands_suffix {
        value * 1_000.0
    } else {
        value
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

pub(super) fn parse_rfc3339_ms(value: &str) -> anyhow::Result<i64> {
    Ok(DateTime::parse_from_rfc3339(value)
        .with_context(|| format!("invalid contract time {value}"))?
        .timestamp_millis())
}

pub(super) async fn resolve_runtime_assets(
    config: &Config,
    client: &reqwest::Client,
) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let mut assets = config.polymarket.assets.clone();
    if !config.polymarket.auto_markets.is_empty() || config.polymarket.target_discovery_enabled {
        let now_secs = Utc::now().timestamp();
        for market in &config.polymarket.auto_markets {
            anyhow::ensure!(
                matches!(market.contract_horizon_secs, 300 | 900),
                "unsupported Polymarket auto horizon {}",
                market.contract_horizon_secs
            );
            for slug in discovery_slugs(
                &market.event_slug_prefix,
                market.contract_horizon_secs,
                now_secs,
            ) {
                let url = format!(
                    "{}/events/slug/{slug}",
                    config.polymarket.gamma_api_url.trim_end_matches('/')
                );
                match fetch_gamma_assets(client, &url, market.contract_horizon_secs).await {
                    Ok(discovered) => merge_discovered_assets(&mut assets, discovered),
                    Err(error) => warn!("Polymarket discovery skipped {slug}: {error:#}"),
                }
            }
        }
        if config.polymarket.target_discovery_enabled {
            match fetch_gamma_target_assets(client, config).await {
                Ok(discovered) => merge_discovered_assets(&mut assets, discovered),
                Err(error) => {
                    record_target_discovery_failure(config);
                    debug!(
                        "Polymarket target discovery deferred: {}",
                        crate::app::concise_error(&error)
                    );
                }
            }
        }
    }
    normalized_assets(&assets)
}

pub(super) fn build_gamma_client(proxy_url: Option<&str>) -> anyhow::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(30));
    if let Some(proxy_url) = proxy_url.filter(|value| !value.trim().is_empty()) {
        builder = builder.proxy(reqwest::Proxy::all(proxy_url)?);
    }
    builder
        .build()
        .context("failed to build Polymarket Gamma client")
}

pub(super) fn gamma_retry_delay(attempt: usize) -> Option<Duration> {
    match attempt {
        1 => Some(Duration::from_millis(200)),
        2 => Some(Duration::from_millis(500)),
        _ => None,
    }
}

pub(super) fn gamma_status_is_retryable(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn gamma_error_is_retryable(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<reqwest::Error>().is_some_and(|error| {
            error.is_connect()
                || error.is_timeout()
                || error.is_body()
                || error.status().is_some_and(gamma_status_is_retryable)
        })
    })
}

pub(super) async fn fetch_gamma_target_assets(
    client: &reqwest::Client,
    config: &Config,
) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let mut attempt = 1;
    loop {
        match fetch_gamma_target_assets_once(client, config).await {
            Ok(assets) => return Ok(assets),
            Err(error) => {
                let Some(delay) =
                    gamma_retry_delay(attempt).filter(|_| gamma_error_is_retryable(&error))
                else {
                    return Err(error);
                };
                debug!(
                    "Polymarket Gamma target request transient on attempt {attempt}/3: {}; retrying in {}ms",
                    crate::app::concise_error(&error),
                    delay.as_millis()
                );
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

async fn fetch_gamma_target_assets_once(
    client: &reqwest::Client,
    config: &Config,
) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let url = format!(
        "{}/public-search",
        config.polymarket.gamma_api_url.trim_end_matches('/')
    );
    let response = client
        .get(&url)
        .query(&[
            ("q", config.polymarket.target_search_query.as_str()),
            ("events_status", "active"),
            ("limit_per_type", "50"),
            ("search_profiles", "false"),
        ])
        .send()
        .await
        .with_context(|| format!("Gamma target search failed {url}"))?
        .error_for_status()
        .with_context(|| format!("Gamma target search returned error {url}"))?;
    let raw = response
        .text()
        .await
        .with_context(|| format!("Gamma target search body failed {url}"))?;
    let now_ms = Utc::now().timestamp_millis();
    let max_end_ms = now_ms.saturating_add(
        i64::try_from(config.polymarket.target_max_expiry_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1_000),
    );
    let mut assets = parse_gamma_target_search(&raw)?
        .into_iter()
        .filter(|asset| {
            asset
                .contract_end_time_ms
                .is_some_and(|end| end > now_ms && end <= max_end_ms)
        })
        .collect::<Vec<_>>();
    assets.sort_by(|left, right| {
        left.contract_end_time_ms
            .cmp(&right.contract_end_time_ms)
            .then_with(|| {
                left.target_price
                    .unwrap_or(f64::INFINITY)
                    .total_cmp(&right.target_price.unwrap_or(f64::INFINITY))
            })
            .then_with(|| left.asset_id.cmp(&right.asset_id))
    });
    assets.truncate(config.polymarket.target_discovery_limit.saturating_mul(2));
    Ok(assets)
}

pub(super) async fn fetch_gamma_assets(
    client: &reqwest::Client,
    url: &str,
    contract_horizon_secs: u64,
) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let mut attempt = 1;
    loop {
        match fetch_gamma_assets_once(client, url, contract_horizon_secs).await {
            Ok(assets) => return Ok(assets),
            Err(error) => {
                let Some(delay) =
                    gamma_retry_delay(attempt).filter(|_| gamma_error_is_retryable(&error))
                else {
                    return Err(error);
                };
                debug!(
                    "Polymarket Gamma request transient on attempt {attempt}/3: {}; retrying in {}ms",
                    crate::app::concise_error(&error),
                    delay.as_millis()
                );
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

async fn fetch_gamma_assets_once(
    client: &reqwest::Client,
    url: &str,
    contract_horizon_secs: u64,
) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("Gamma request failed {url}"))?
        .error_for_status()
        .with_context(|| format!("Gamma returned error {url}"))?;
    let raw = response
        .text()
        .await
        .with_context(|| format!("Gamma response body failed {url}"))?;
    parse_gamma_event_assets(&raw, contract_horizon_secs)
}

pub(super) async fn fetch_rest_midpoints(
    client: &reqwest::Client,
    clob_api_url: &str,
    requested_asset_ids: &[String],
) -> anyhow::Result<Vec<RestMidpointQuote>> {
    if requested_asset_ids.is_empty() {
        return Ok(Vec::new());
    }
    let request = requested_asset_ids
        .iter()
        .map(|asset_id| RestMidpointRequest { token_id: asset_id })
        .collect::<Vec<_>>();
    let response = client
        .post(format!("{}/midpoints", clob_api_url.trim_end_matches('/')))
        .json(&request)
        .send()
        .await
        .context("Polymarket REST midpoint request failed")?
        .error_for_status()
        .context("Polymarket REST midpoint returned error")?;
    let raw = response
        .text()
        .await
        .context("Polymarket REST midpoint response body failed")?;
    parse_rest_midpoints(&raw, requested_asset_ids)
}

pub(super) fn merge_discovered_assets(
    assets: &mut Vec<PolymarketAssetConfig>,
    discovered: Vec<PolymarketAssetConfig>,
) {
    for asset in discovered {
        if let Some(existing) = assets
            .iter_mut()
            .find(|existing| existing.asset_id.trim() == asset.asset_id.trim())
        {
            *existing = asset;
        } else {
            assets.push(asset);
        }
    }
}

pub(super) fn preserve_active_assets_when_refresh_is_partial(
    refreshed: &mut Vec<PolymarketAssetConfig>,
    previous: &[PolymarketAssetConfig],
    now_ms: i64,
) {
    let active_assets = previous
        .iter()
        .filter(|asset| {
            asset
                .contract_start_time_ms
                .is_none_or(|start| now_ms >= start)
                && asset.contract_end_time_ms.is_none_or(|end| now_ms < end)
        })
        .cloned()
        .collect::<Vec<_>>();
    for asset in active_assets {
        let already_refreshed = refreshed
            .iter()
            .any(|candidate| candidate.asset_id.trim() == asset.asset_id.trim());
        if !already_refreshed {
            refreshed.push(asset);
        }
    }
}

pub(super) fn asset_labels(assets: &[PolymarketAssetConfig]) -> HashMap<String, String> {
    assets
        .iter()
        .map(|asset| (asset.asset_id.clone(), asset.label.clone()))
        .collect()
}

pub(super) fn asset_id_set(assets: &[PolymarketAssetConfig]) -> Vec<String> {
    let mut ids = assets
        .iter()
        .map(|asset| asset.asset_id.clone())
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

pub(super) fn subscription_asset_ids(assets: &[PolymarketAssetConfig], now_ms: i64) -> Vec<String> {
    assets
        .iter()
        .filter(|asset| {
            asset
                .contract_start_time_ms
                .is_none_or(|start| now_ms >= start)
                && asset.contract_end_time_ms.is_none_or(|end| now_ms < end)
        })
        .map(|asset| asset.asset_id.clone())
        .collect()
}

pub(super) fn record_registry_failure(config: &Config, error: &anyhow::Error) {
    warn!("failed to publish Polymarket resolved assets: {error:#}");
    if let Err(slo_error) = crate::slo::append_feed_observation_jsonl(
        std::path::Path::new(&config.slo.artifacts_dir),
        "polymarket_resolved_assets",
        crate::slo::FeedObservation::dropped(1),
    ) {
        warn!("failed to record Polymarket resolved assets SLO: {slo_error:#}");
    }
}

pub(super) fn normalized_assets(
    assets: &[PolymarketAssetConfig],
) -> anyhow::Result<Vec<PolymarketAssetConfig>> {
    let mut normalized = Vec::new();
    for asset in assets {
        let asset_id = asset.asset_id.trim();
        anyhow::ensure!(!asset_id.is_empty(), "Polymarket asset_id cannot be empty");
        if normalized
            .iter()
            .any(|existing: &PolymarketAssetConfig| existing.asset_id == asset_id)
        {
            continue;
        }
        normalized.push(PolymarketAssetConfig {
            asset_id: asset_id.to_string(),
            label: asset.label.trim().to_string(),
            market_key: asset.market_key.trim().to_string(),
            question: asset.question.trim().to_string(),
            outcome_label: asset.outcome_label.trim().to_string(),
            contract_kind: asset.contract_kind,
            target_price: asset.target_price,
            supports_direction: asset.supports_direction,
            contract_horizon_secs: asset.contract_horizon_secs,
            contract_start_time_ms: asset.contract_start_time_ms,
            contract_end_time_ms: asset.contract_end_time_ms,
        });
    }
    anyhow::ensure!(
        !normalized.is_empty(),
        "未配置 Polymarket token_id；请在 polymarket.assets 中填写，或使用 --asset-id"
    );
    Ok(normalized)
}
