use super::*;

pub fn load_lead5m_future_state(output_dir: &Path) -> anyhow::Result<Lead5mFutureStateV1> {
    let path = output_dir.join(LEAD5M_FUTURE_STATE_FILE);
    let state: Lead5mFutureStateV1 = serde_json::from_slice(
        &fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?,
    )
    .with_context(|| format!("invalid Lead5m future OOS state {}", path.display()))?;
    validate_state_identity(&state)?;
    Ok(state)
}

pub fn load_lead5m_future_report(output_dir: &Path) -> anyhow::Result<Lead5mFutureReportV1> {
    let state = load_lead5m_future_state(output_dir)?;
    let path = output_dir.join(LEAD5M_FUTURE_REPORT_FILE);
    let report: Lead5mFutureReportV1 = serde_json::from_slice(
        &fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?,
    )
    .with_context(|| format!("invalid Lead5m future OOS report {}", path.display()))?;
    ensure!(
        report.schema_version == "ten_minute_m0_lead5m_future_report.v1"
            && report.identity_sha256 == state.identity_sha256,
        "Lead5m future OOS report identity mismatch"
    );
    Ok(report)
}

pub(super) fn verify_reference_poly_source_prefixes(
    reference_hashes: &BTreeMap<String, String>,
    loaded_source_files: &[String],
) -> anyhow::Result<()> {
    let loaded_source_files = loaded_source_files.iter().collect::<BTreeSet<_>>();
    for (source, expected_sha256) in reference_hashes {
        ensure!(
            loaded_source_files.contains(source),
            "verified reference Poly source is missing from the supplied stream: {source}"
        );
        let bytes = fs::read(source)
            .with_context(|| format!("failed to verify reference Poly source {source}"))?;
        let mut digest = Sha256::new();
        let mut matched = false;
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            digest.update(line);
            if format!("{:x}", digest.clone().finalize()) == *expected_sha256 {
                matched = true;
                break;
            }
        }
        ensure!(
            matched,
            "supplied Poly stream does not preserve the verified reference source as an exact append-only prefix: {source}"
        );
    }
    Ok(())
}

pub(super) fn validate_state_identity(state: &Lead5mFutureStateV1) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == "ten_minute_m0_lead5m_future_state.v1"
            && state.identity.schema_version == "ten_minute_m0_lead5m_future_identity.v1"
            && state.identity.validation_protocol_version == "ten_minute_m0_lead5m_future_oos.v1",
        "unsupported Lead5m future OOS state identity"
    );
    state.identity.requirements.validate()?;
    ensure!(
        state.identity_sha256
            == format!(
                "sha256:{}",
                sha256_hex(&serde_json::to_vec(&state.identity)?)
            ),
        "Lead5m future OOS identity hash mismatch"
    );
    ensure!(
        state.identity.horizon_ms == 600_000
            && state.identity.settlement_price_source == "AggTradeLast"
            && state.identity.settlement_price_protocol == SETTLEMENT_PRICE_PROTOCOL,
        "Lead5m future OOS settlement identity mismatch"
    );
    Ok(())
}

pub(super) fn append_future_event(path: &Path, event: &Lead5mFutureEventV1) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.exists() && path.metadata()?.len() > 0 {
        let mut reader = BufReader::new(File::open(path)?);
        let mut header = String::new();
        reader.read_line(&mut header)?;
        ensure!(
            header.trim_end_matches(['\r', '\n']) == LEAD5M_FUTURE_EVENTS_HEADER,
            "incompatible Lead5m future OOS event CSV header"
        );
    }
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if needs_header {
        writeln!(file, "{LEAD5M_FUTURE_EVENTS_HEADER}")?;
    }
    let event_hash = future_event_hash(event)?;
    let fields = future_event_fields(event, &event_hash);
    writeln!(
        file,
        "{}",
        fields
            .iter()
            .map(|field| trading_infra::storage::csv::escape_field(field))
            .collect::<Vec<_>>()
            .join(",")
    )?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn load_future_events(
    path: &Path,
) -> anyhow::Result<BTreeMap<String, Lead5mFutureEventV1>> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(BTreeMap::new());
    };
    ensure!(
        header == LEAD5M_FUTURE_EVENTS_HEADER,
        "incompatible Lead5m future OOS event CSV header"
    );
    let mut events = BTreeMap::new();
    for line in lines {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = trading_infra::storage::csv::parse_line(&line);
        let (event, recorded_hash) = parse_future_event_fields(&fields)?;
        let calculated_hash = future_event_hash(&event)?;
        ensure!(
            recorded_hash == calculated_hash,
            "Lead5m future event hash mismatch for {}",
            event.canonical_event_id
        );
        if let Some(existing) = events.get(&event.canonical_event_id) {
            ensure!(
                future_event_hash(existing)? == calculated_hash,
                "conflicting duplicate Lead5m future event {}",
                event.canonical_event_id
            );
        } else {
            events.insert(event.canonical_event_id.clone(), event);
        }
    }
    Ok(events)
}

fn future_event_fields(event: &Lead5mFutureEventV1, event_hash: &str) -> Vec<String> {
    vec![
        event.schema_version.clone(),
        event.canonical_event_id.clone(),
        event_hash.into(),
        event.source_sample_id.clone(),
        event.source_event_cluster_id.clone(),
        event.window_start_ms.to_string(),
        event.sample_time_ms.to_string(),
        event.quote_event_time_ms.to_string(),
        event.target_ms.to_string(),
        event.actual_up.to_string(),
        event.active_leg_up_probability.to_string(),
        event.raw_structural_up_probability.to_string(),
        event.frozen_training_rate.to_string(),
        event.active_leg_quote_age_ms.to_string(),
        event.active_leg_spread.to_string(),
        event.remaining_volatility_bps.to_string(),
        match event.session {
            Lead5mFutureSessionV1::Asia => "asia",
            Lead5mFutureSessionV1::Europe => "europe",
            Lead5mFutureSessionV1::Us => "us",
        }
        .into(),
        match event.volatility_bucket {
            Lead5mFutureVolatilityBucketV1::Low => "low",
            Lead5mFutureVolatilityBucketV1::Mid => "mid",
            Lead5mFutureVolatilityBucketV1::High => "high",
        }
        .into(),
        event.settlement_price_protocol.clone(),
        event.protocol_version.clone(),
        event.feature_version.clone(),
    ]
}

fn parse_future_event_fields(fields: &[String]) -> anyhow::Result<(Lead5mFutureEventV1, String)> {
    ensure!(fields.len() == 21, "malformed Lead5m future OOS event row");
    let parse_i64 = |index: usize| -> anyhow::Result<i64> {
        fields[index]
            .parse()
            .with_context(|| format!("invalid event integer field {index}"))
    };
    let parse_f64 = |index: usize| -> anyhow::Result<f64> {
        let value = fields[index]
            .parse::<f64>()
            .with_context(|| format!("invalid event float field {index}"))?;
        ensure!(value.is_finite(), "non-finite event float field {index}");
        Ok(value)
    };
    ensure!(
        fields[0] == "ten_minute_m0_lead5m_future_event.v1",
        "unsupported Lead5m future event schema"
    );
    let session = match fields[16].as_str() {
        "asia" => Lead5mFutureSessionV1::Asia,
        "europe" => Lead5mFutureSessionV1::Europe,
        "us" => Lead5mFutureSessionV1::Us,
        _ => anyhow::bail!("invalid Lead5m future session"),
    };
    let volatility_bucket = match fields[17].as_str() {
        "low" => Lead5mFutureVolatilityBucketV1::Low,
        "mid" => Lead5mFutureVolatilityBucketV1::Mid,
        "high" => Lead5mFutureVolatilityBucketV1::High,
        _ => anyhow::bail!("invalid Lead5m future volatility bucket"),
    };
    Ok((
        Lead5mFutureEventV1 {
            schema_version: fields[0].clone(),
            canonical_event_id: fields[1].clone(),
            source_sample_id: fields[3].clone(),
            source_event_cluster_id: fields[4].clone(),
            window_start_ms: parse_i64(5)?,
            sample_time_ms: parse_i64(6)?,
            quote_event_time_ms: parse_i64(7)?,
            target_ms: parse_i64(8)?,
            actual_up: parse_f64(9)?,
            active_leg_up_probability: parse_f64(10)?,
            raw_structural_up_probability: parse_f64(11)?,
            frozen_training_rate: parse_f64(12)?,
            active_leg_quote_age_ms: parse_i64(13)?,
            active_leg_spread: parse_f64(14)?,
            remaining_volatility_bps: parse_f64(15)?,
            session,
            volatility_bucket,
            settlement_price_protocol: fields[18].clone(),
            protocol_version: fields[19].clone(),
            feature_version: fields[20].clone(),
        },
        fields[2].clone(),
    ))
}

pub(super) fn future_event_hash(event: &Lead5mFutureEventV1) -> anyhow::Result<String> {
    let mut canonical = event.clone();
    canonical.source_sample_id.clear();
    canonical.source_event_cluster_id.clear();
    let bytes = serde_json::to_vec(&canonical)?;
    Ok(sha256_prefixed(&bytes))
}
