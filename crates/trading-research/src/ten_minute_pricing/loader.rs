use super::*;

pub fn load_ten_minute_pricing_markouts(
    path: &Path,
    max_markout_lag_ms: i64,
) -> anyhow::Result<LoadedTenMinutePricingMarkouts> {
    ensure!(
        max_markout_lag_ms >= 0,
        "maximum ten-minute markout lag must be non-negative"
    );
    if !path.exists() {
        return Ok(LoadedTenMinutePricingMarkouts {
            input_rows: 0,
            accepted: Vec::new(),
            rejected_legacy_schema: 0,
            rejected_late: 0,
            rejected_incomplete: 0,
            rejected_inconsistent_contract: 0,
            rejected_protocol_mismatch: 0,
            rejected_settlement_source: 0,
        });
    }
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open ten-minute markouts {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("ten-minute markout CSV is empty")?;
    let columns = parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let required = [
        "schema_version",
        "sample_id",
        "event_cluster_id",
        "sample_time",
        "target_markout_time",
        "lag_ms",
        "timely",
        "outcome",
        "up_result_r",
        "up_probability",
        "pricing_ready",
        "calibrated",
        "shadow_actionable",
    ];
    ensure!(
        required.iter().all(|name| indexes.contains_key(name)),
        "ten-minute markout CSV is missing required v1 columns"
    );

    let mut loaded = LoadedTenMinutePricingMarkouts {
        input_rows: 0,
        accepted: Vec::new(),
        rejected_legacy_schema: 0,
        rejected_late: 0,
        rejected_incomplete: 0,
        rejected_inconsistent_contract: 0,
        rejected_protocol_mismatch: 0,
        rejected_settlement_source: 0,
    };
    for line in lines {
        let fields = parse_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        loaded.input_rows += 1;
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        let schema_version = get("schema_version");
        if !matches!(
            schema_version,
            Some(MARKOUT_SCHEMA_V1 | MARKOUT_SCHEMA_V2 | MARKOUT_SCHEMA_V3 | MARKOUT_SCHEMA_V4)
        ) {
            loaded.rejected_legacy_schema += 1;
            continue;
        }
        let Some(lag_ms) = get("lag_ms").and_then(|value| value.parse::<i64>().ok()) else {
            loaded.rejected_incomplete += 1;
            continue;
        };
        if get("timely").and_then(parse_bool) != Some(true)
            || lag_ms < 0
            || lag_ms > max_markout_lag_ms
        {
            loaded.rejected_late += 1;
            continue;
        }
        let record = (|| {
            let sample_id = nonempty(get("sample_id"))?.to_string();
            let feature_version = nonempty(get("feature_version")).map(str::to_string);
            let protocol_hash = nonempty(get("protocol_hash")).map(str::to_string);
            let settlement_price_source =
                nonempty(get("settlement_price_source")).map(str::to_string);
            let event_cluster_id = nonempty(get("event_cluster_id"))?.to_string();
            let sample_time_ms = parse_timestamp_ms(get("sample_time")?)?;
            let target_markout_ms = parse_timestamp_ms(get("target_markout_time")?)?;
            let up_probability = parse_probability(get("up_probability")?)?;
            let up_result_r = get("up_result_r")?.parse::<f64>().ok()?;
            let pricing_ready = parse_bool(get("pricing_ready")?)?;
            let calibrated = parse_bool(get("calibrated")?)?;
            let shadow_actionable = parse_bool(get("shadow_actionable")?)?;
            let raw_structural_up_probability = if matches!(
                schema_version,
                Some(MARKOUT_SCHEMA_V2 | MARKOUT_SCHEMA_V3 | MARKOUT_SCHEMA_V4)
            ) {
                get("raw_structural_up_probability")
                    .filter(|value| !value.trim().is_empty())
                    .and_then(parse_probability)
            } else if calibrated {
                None
            } else {
                Some(up_probability)
            };
            let fair_up_probability = if matches!(
                schema_version,
                Some(MARKOUT_SCHEMA_V2 | MARKOUT_SCHEMA_V3 | MARKOUT_SCHEMA_V4)
            ) {
                get("fair_up_probability")
                    .filter(|value| !value.trim().is_empty())
                    .and_then(parse_probability)
            } else if calibrated {
                Some(up_probability)
            } else {
                None
            };
            let context = get("context_json")
                .filter(|value| !value.trim().is_empty())
                .and_then(|value| serde_json::from_str(value).ok());
            if !pricing_ready || !up_result_r.is_finite() {
                return None;
            }
            let (up_win, flat) = match get("outcome")? {
                "WIN" => (true, false),
                "FLAT" => (false, true),
                "LOSS" => {
                    let flat = match (get("strike_price"), get("settlement_price")) {
                        (Some(strike), Some(settlement)) => {
                            let strike = strike.parse::<f64>().ok()?;
                            let settlement = settlement.parse::<f64>().ok()?;
                            strike.is_finite() && settlement.is_finite() && strike == settlement
                        }
                        _ => false,
                    };
                    (false, flat)
                }
                _ => return None,
            };
            Some(PricingMarkoutRecord {
                sample_id,
                feature_version,
                protocol_hash,
                settlement_price_source,
                event_cluster_id,
                sample_time_ms,
                target_markout_ms,
                up_probability,
                raw_structural_up_probability,
                fair_up_probability,
                up_win,
                flat,
                up_result_r,
                calibrated,
                shadow_actionable,
                context,
            })
        })();
        if let Some(record) = record {
            loaded.accepted.push(record);
        } else {
            loaded.rejected_incomplete += 1;
        }
    }
    let mut canonical_contracts = HashMap::<String, (i64, Option<f64>, bool, bool)>::new();
    let mut inconsistent_events = HashSet::new();
    for record in &loaded.accepted {
        let strike_price = record
            .context
            .as_ref()
            .and_then(|context| context.base.strike_price);
        let contract = (
            record.target_markout_ms,
            strike_price,
            record.up_win,
            record.flat,
        );
        if let Some(existing) = canonical_contracts.get(&record.event_cluster_id) {
            let strike_changed = existing
                .1
                .zip(strike_price)
                .is_some_and(|(left, right)| !same_contract_price(left, right));
            if existing.0 != contract.0
                || strike_changed
                || existing.2 != contract.2
                || existing.3 != contract.3
            {
                inconsistent_events.insert(record.event_cluster_id.clone());
            }
        } else {
            canonical_contracts.insert(record.event_cluster_id.clone(), contract);
        }
    }
    if !inconsistent_events.is_empty() {
        let before = loaded.accepted.len();
        loaded
            .accepted
            .retain(|record| !inconsistent_events.contains(&record.event_cluster_id));
        loaded.rejected_inconsistent_contract = before - loaded.accepted.len();
    }
    Ok(loaded)
}

pub fn load_ten_minute_pricing_markouts_for_protocol(
    path: &Path,
    max_markout_lag_ms: i64,
    expected_feature_version: &str,
    expected_protocol_hash: &str,
) -> anyhow::Result<LoadedTenMinutePricingMarkouts> {
    ensure!(
        !expected_feature_version.is_empty() && !expected_protocol_hash.is_empty(),
        "expected ten-minute feature version and protocol hash must be non-empty"
    );
    let mut loaded = load_ten_minute_pricing_markouts(path, max_markout_lag_ms)?;
    let before = loaded.accepted.len();
    loaded.accepted.retain(|record| {
        record.feature_version.as_deref() == Some(expected_feature_version)
            && record.protocol_hash.as_deref() == Some(expected_protocol_hash)
    });
    loaded.rejected_protocol_mismatch += before - loaded.accepted.len();
    let before = loaded.accepted.len();
    loaded
        .accepted
        .retain(|record| record.settlement_price_source.as_deref() == Some("AggTradeLast"));
    loaded.rejected_settlement_source += before - loaded.accepted.len();
    Ok(loaded)
}

pub(super) fn same_contract_price(left: f64, right: f64) -> bool {
    let tolerance = left.abs().max(right.abs()).max(1.0) * 1e-10;
    (left - right).abs() <= tolerance
}
