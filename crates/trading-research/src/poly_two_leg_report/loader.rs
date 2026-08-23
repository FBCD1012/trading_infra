use super::*;

pub(super) fn discover_sources(active_path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let parent = active_path.parent().unwrap_or_else(|| Path::new("."));
    let active_name = active_path
        .file_name()
        .and_then(|value| value.to_str())
        .with_context(|| format!("invalid markout path {}", active_path.display()))?;
    if !parent.exists() {
        return Ok(Vec::new());
    }
    let archive_prefix = format!("{active_name}.");
    let mut sources = std::fs::read_dir(parent)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if name == active_name {
                return Some((0_usize, path));
            }
            let suffix = name.strip_prefix(&archive_prefix)?;
            let numeric = suffix.strip_suffix(".gz").unwrap_or(suffix);
            Some((numeric.parse::<usize>().ok()?, path))
        })
        .collect::<Vec<_>>();
    sources.sort_by(|left, right| right.0.cmp(&left.0));
    Ok(sources.into_iter().map(|(_, path)| path).collect())
}

pub(super) fn visit_source(
    path: &Path,
    visit: impl FnMut(
        Result<PolyTwoLegReportRow, PolyTwoLegParseRejectionReasonV1>,
    ) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if path.extension().is_some_and(|extension| extension == "gz") {
        let mut child = Command::new("gzip")
            .args(["-cd"])
            .arg(path)
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to read gzip archive {}", path.display()))?;
        let stdout = child.stdout.take().context("gzip stdout unavailable")?;
        visit_reader(BufReader::new(stdout), path, visit)?;
        let status = child.wait()?;
        ensure!(status.success(), "gzip failed to read {}", path.display());
        return Ok(());
    }
    let file = File::open(path)?;
    visit_reader(BufReader::new(file), path, visit)
}

pub(super) fn visit_reader<R: BufRead>(
    reader: R,
    path: &Path,
    mut visit: impl FnMut(
        Result<PolyTwoLegReportRow, PolyTwoLegParseRejectionReasonV1>,
    ) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut lines = reader.lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(());
    };
    let columns = parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for line in lines {
        let line = line.with_context(|| format!("failed to read {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = parse_line(&line);
        visit(parse_row(&fields, &indexes))?;
    }
    Ok(())
}

pub(super) fn parse_row(
    fields: &[String],
    indexes: &BTreeMap<&str, usize>,
) -> Result<PolyTwoLegReportRow, PolyTwoLegParseRejectionReasonV1> {
    use PolyTwoLegParseRejectionReasonV1 as Rejection;
    let field = |name: &str| {
        indexes
            .get(name)
            .and_then(|index| fields.get(*index))
            .map(String::as_str)
    };
    let required = |name: &str| field(name).ok_or(Rejection::MissingRequiredField);
    let schema = required("schema_version")?;
    if schema != "poly_two_leg_markout.v3" {
        return Err(Rejection::UnsupportedSchema);
    }
    let settlement_price_source = required("settlement_price_source")?;
    if settlement_price_source != "AggTradeLast" {
        return Err(Rejection::UnsupportedSettlementSource);
    }
    let settlement_price_protocol = required("settlement_price_protocol")?;
    if settlement_price_protocol != SETTLEMENT_PRICE_PROTOCOL {
        return Err(Rejection::UnsupportedSettlementProtocol);
    }
    let timely = required("timely")?
        .parse::<bool>()
        .map_err(|_| Rejection::InvalidRequiredField)?;
    let up_win = required("up_win")?
        .parse::<bool>()
        .map_err(|_| Rejection::InvalidRequiredField)?;
    let sample_time_ms =
        parse_time_ms(required("sample_time")?).ok_or(Rejection::InvalidRequiredField)?;
    let target_markout_ms = field("target_markout_time")
        .and_then(parse_time_ms)
        .unwrap_or(sample_time_ms + 600_000);
    let pricing_context = field("pricing_context_json")
        .filter(|value| !value.is_empty())
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok());
    Ok(PolyTwoLegReportRow {
        schema_version: schema.to_string(),
        settlement_price_source: settlement_price_source.to_string(),
        settlement_price_protocol: settlement_price_protocol.to_string(),
        sample_id: required("sample_id")?.to_string(),
        event_cluster_id: required("event_cluster_id")?.to_string(),
        sample_phase: required("sample_phase")?.to_string(),
        window_start_ms: pricing_context
            .as_ref()
            .and_then(|value| value.pointer("/base/window_start_ms"))
            .and_then(serde_json::Value::as_i64)
            .unwrap_or_else(|| sample_time_ms.div_euclid(600_000) * 600_000),
        sample_time_ms,
        target_markout_ms,
        timely,
        up_win,
        outcome: required("outcome")?.to_string(),
        up_result_r: required("up_result_r")?
            .parse()
            .map_err(|_| Rejection::InvalidRequiredField)?,
        active_leg_up_probability: parse_optional(field("active_leg_up_probability")),
        z_to_strike: parse_optional(field("z_to_strike")),
        remaining_volatility_bps: field("remaining_volatility_bps")
            .and_then(|value| value.parse().ok())
            .or_else(|| {
                pricing_context.as_ref().and_then(|value| {
                    value
                        .pointer("/base/remaining_volatility_bps")
                        .and_then(serde_json::Value::as_f64)
                })
            }),
        active_leg_quote_age_ms: field("active_leg_quote_age_ms")
            .and_then(|value| value.parse().ok()),
        active_leg_spread: parse_optional(field("active_leg_spread")),
        probability_change_10s: parse_optional(field("probability_change_10s")),
        probability_change_30s: parse_optional(field("probability_change_30s")),
        poly_path_up_probability: parse_optional(field("poly_path_up_probability")),
        poly_path_ready: field("poly_path_ready")
            .and_then(|value| value.parse().ok())
            .unwrap_or(false),
        binance_raw_up_probability: parse_optional(field("binance_raw_up_probability")),
        binance_fair_up_probability: parse_optional(field("binance_fair_up_probability")),
        binance_ready: field("binance_ready")
            .and_then(|value| value.parse().ok())
            .unwrap_or(false),
        fused_up_probability: parse_optional(field("fused_up_probability")),
        fused_ready: field("fused_ready")
            .and_then(|value| value.parse().ok())
            .unwrap_or(false),
        poly_backoff_level: field("poly_backoff_level").unwrap_or("").to_string(),
        fused_backoff_level: field("fused_backoff_level").unwrap_or("").to_string(),
        markov_model_version: field("markov_model_version").unwrap_or("").to_string(),
        binance_model_version: field("binance_model_version").unwrap_or("").to_string(),
        fusion_model_version: field("fusion_model_version").unwrap_or("").to_string(),
        protocol_version: field("protocol_version").unwrap_or("").to_string(),
        feature_version: field("feature_version").unwrap_or("").to_string(),
    })
}

pub(super) fn parse_optional(value: Option<&str>) -> Option<f64> {
    value
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
}

pub(super) fn parse_time_ms(value: &str) -> Option<i64> {
    value.parse::<i64>().ok().or_else(|| {
        DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|value| value.timestamp_millis())
    })
}
