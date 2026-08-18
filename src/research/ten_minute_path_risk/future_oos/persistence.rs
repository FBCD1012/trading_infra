use super::*;

pub fn load_path_risk_runtime_identity(
    output_dir: &Path,
) -> anyhow::Result<PathRiskRuntimeIdentity> {
    let path = output_dir.join(PATH_RISK_IDENTITY_FILE);
    let identity: PathRiskRuntimeIdentity = load_json(&path)?;
    ensure!(
        identity.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !identity.actionable,
        "unsupported or actionable PathRisk identity"
    );
    ensure!(
        identity.identity_sha256 == identity_hash(&identity)?,
        "PathRisk identity hash mismatch"
    );
    Ok(identity)
}

pub fn load_path_risk_runtime_state(output_dir: &Path) -> anyhow::Result<PathRiskRuntimeState> {
    let path = output_dir.join(PATH_RISK_RUNTIME_STATE_FILE);
    let state: PathRiskRuntimeState = load_json(&path)?;
    ensure!(
        state.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !state.actionable,
        "unsupported or actionable PathRisk runtime state"
    );
    for event in &state.events {
        validate_runtime_event(event)?;
    }
    Ok(state)
}

pub fn load_path_risk_oos_report(output_dir: &Path) -> anyhow::Result<PathRiskOosReport> {
    let path = output_dir.join(PATH_RISK_OOS_REPORT_FILE);
    let report: PathRiskOosReport = load_json(&path)?;
    ensure!(
        report.schema_version == PATH_RISK_RUNTIME_SCHEMA_VERSION && !report.actionable,
        "unsupported or actionable PathRisk OOS report"
    );
    Ok(report)
}

pub(super) fn append_prediction_rows(
    output_dir: &Path,
    events: &[PathRiskRuntimeEvent],
) -> anyhow::Result<()> {
    let path = output_dir.join(PATH_RISK_PREDICTIONS_FILE);
    let existing = existing_keys(&path)?;
    let mut file = OpenOptions::new().append(true).open(&path)?;
    for event in events {
        for (phase, phase_state) in &event.phases {
            let key = format!("{},{}", event.window_id, phase_label(*phase));
            if existing.contains(&key) {
                continue;
            }
            let Some(prediction) = &phase_state.prediction else {
                continue;
            };
            writeln!(
                file,
                "{},{},{},{},{},{},{},{:.8},{},false",
                csv_quote(&event.window_id),
                phase_label(*phase),
                prediction.scheduled_observation_ms,
                prediction.predicted_at_ms,
                prediction.snapshot_time_ms,
                prediction.snapshot_age_ms,
                csv_quote(&prediction.observation_id),
                prediction.observation_price,
                csv_quote(&serde_json::to_string(&prediction.distribution)?),
            )?;
        }
    }
    file.sync_data()?;
    Ok(())
}

pub(super) fn append_settlement_rows(
    output_dir: &Path,
    events: &[PathRiskRuntimeEvent],
) -> anyhow::Result<()> {
    let path = output_dir.join(PATH_RISK_SETTLEMENTS_FILE);
    let existing = existing_keys(&path)?;
    let mut file = OpenOptions::new().append(true).open(&path)?;
    for event in events {
        for (phase, phase_state) in &event.phases {
            let key = format!("{},{}", event.window_id, phase_label(*phase));
            if existing.contains(&key) {
                continue;
            }
            let Some(settlement) = &phase_state.settlement else {
                continue;
            };
            let coverage = serde_json::json!({
                "upper": [settlement.upper_p50_covered, settlement.upper_p80_covered, settlement.upper_p95_covered],
                "lower": [settlement.lower_p50_covered, settlement.lower_p80_covered, settlement.lower_p95_covered],
            });
            writeln!(
                file,
                "{},{},{},{:.8},{:.8},{},{},{},{},false",
                csv_quote(&event.window_id),
                phase_label(*phase),
                settlement.settled_at_ms,
                settlement.max_up_bps,
                settlement.max_down_bps,
                settlement.max_up_offset_ms,
                settlement.max_down_offset_ms,
                settlement.first_material_side,
                csv_quote(&coverage.to_string()),
            )?;
        }
    }
    file.sync_data()?;
    Ok(())
}

pub(super) fn append_coverage_settlement_rows(
    output_dir: &Path,
    events: &[PathRiskRuntimeEvent],
) -> anyhow::Result<()> {
    let path = output_dir.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE);
    ensure_csv(&path, COVERAGE_SETTLEMENT_HEADER)?;
    let existing = existing_coverage_keys(&path)?;
    let mut file = OpenOptions::new().append(true).open(&path)?;
    for event in events {
        for (phase, phase_state) in &event.phases {
            let key = format!("{},{}", event.window_id, phase_label(*phase));
            if existing.contains(&key) {
                continue;
            }
            let (Some(prediction), Some(settlement)) =
                (&phase_state.prediction, &phase_state.settlement)
            else {
                continue;
            };
            let upper = &prediction.distribution.upper_excursion;
            let lower = &prediction.distribution.lower_excursion;
            let upper_breached = settlement.max_up_bps > upper.p80;
            let lower_breached = settlement.max_down_bps > lower.p80;
            let coverage_status = if upper_breached || lower_breached {
                "breached_p80"
            } else {
                "within_p80"
            };
            let breach_sides = match (upper_breached, lower_breached) {
                (false, false) => "none",
                (true, false) => "upper",
                (false, true) => "lower",
                (true, true) => "both",
            };
            let fields = vec![
                csv_quote(COVERAGE_SETTLEMENT_SCHEMA_VERSION),
                csv_quote(&event.window_id),
                phase_label(*phase).to_string(),
                csv_quote(&prediction.distribution.model_version),
                prediction.scheduled_observation_ms.to_string(),
                prediction.predicted_at_ms.to_string(),
                prediction.snapshot_time_ms.to_string(),
                prediction.snapshot_age_ms.to_string(),
                csv_quote(&prediction.observation_id),
                format!("{:.8}", prediction.observation_price),
                settlement.settled_at_ms.to_string(),
                format!("{:.8}", upper.p50),
                format!("{:.8}", upper.p80),
                format!("{:.8}", upper.p95),
                format!("{:.8}", lower.p50),
                format!("{:.8}", lower.p80),
                format!("{:.8}", lower.p95),
                format!("{:.8}", settlement.max_up_bps),
                format!("{:.8}", settlement.max_down_bps),
                settlement.max_up_offset_ms.to_string(),
                settlement.max_down_offset_ms.to_string(),
                csv_quote(&settlement.first_material_side),
                coverage_status.to_string(),
                breach_sides.to_string(),
                coverage_bucket(settlement.max_up_bps, upper.p50, upper.p80, upper.p95).into(),
                coverage_bucket(settlement.max_down_bps, lower.p50, lower.p80, lower.p95).into(),
                "coverage_not_accuracy".into(),
                "false".into(),
            ];
            writeln!(file, "{}", fields.join(","))?;
        }
    }
    file.sync_data()?;
    Ok(())
}

fn coverage_bucket(actual: f64, p50: f64, p80: f64, p95: f64) -> &'static str {
    if actual <= p50 {
        "within_p50"
    } else if actual <= p80 {
        "within_p80"
    } else if actual <= p95 {
        "within_p95"
    } else {
        "outside_p95"
    }
}

fn existing_coverage_keys(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let file = fs::File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("PathRisk coverage settlements CSV is empty")?;
    ensure!(
        header == COVERAGE_SETTLEMENT_HEADER,
        "PathRisk coverage settlements CSV header mismatch"
    );
    let indexes = csv_indexes(&header);
    let mut keys = BTreeSet::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        let Some(window_id) = csv_field(&fields, &indexes, "window_id") else {
            continue;
        };
        let Some(phase) = csv_field(&fields, &indexes, "phase") else {
            continue;
        };
        keys.insert(format!("{window_id},{phase}"));
    }
    Ok(keys)
}

fn existing_keys(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let file = fs::File::open(path)?;
    let mut keys = BTreeSet::new();
    for line in BufReader::new(file).lines().skip(1) {
        let fields = split_csv_line(&line?);
        if fields.len() >= 2 {
            keys.insert(format!("{},{}", fields[0], fields[1]));
        }
    }
    Ok(keys)
}

pub(super) fn initialize_csv(path: &Path, header: &str) -> anyhow::Result<()> {
    ensure!(
        !path.exists(),
        "PathRisk runtime CSV already exists: {}",
        path.display()
    );
    let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
    writeln!(file, "{header}")?;
    file.sync_all()?;
    Ok(())
}

fn ensure_csv(path: &Path, header: &str) -> anyhow::Result<()> {
    match OpenOptions::new().create_new(true).write(true).open(path) {
        Ok(mut file) => {
            writeln!(file, "{header}")?;
            file.sync_all()?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = BufReader::new(fs::File::open(path)?)
                .lines()
                .next()
                .transpose()?
                .unwrap_or_default();
            ensure!(existing == header, "PathRisk runtime CSV header mismatch");
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn phase_label(phase: PathRiskPhase) -> &'static str {
    match phase {
        PathRiskPhase::Seconds120 => "120",
        PathRiskPhase::Seconds180 => "180",
    }
}

pub(super) fn identity_hash(identity: &PathRiskRuntimeIdentity) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    Ok(sha256_hex(&serde_json::to_vec(&unsigned)?))
}

fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> anyhow::Result<T> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid JSON {}", path.display()))
}

pub(super) fn write_json_atomic<T: Serialize>(
    path: &Path,
    value: &T,
    replace: bool,
) -> anyhow::Result<()> {
    if !replace {
        ensure!(
            !path.exists(),
            "PathRisk output already exists: {}",
            path.display()
        );
    }
    trading_infra::storage::atomic_json::write_pretty(path, value)
}

pub(super) fn write_bytes_atomic(path: &Path, bytes: &[u8], replace: bool) -> anyhow::Result<()> {
    if !replace {
        ensure!(
            !path.exists(),
            "PathRisk output already exists: {}",
            path.display()
        );
    }
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn csv_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

#[cfg(test)]
mod coverage_settlement_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn coverage_settlement_v2_persists_frozen_prediction_and_realized_path() {
        let root =
            std::env::temp_dir().join(format!("path-risk-coverage-v2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let event = settled_event();

        append_coverage_settlement_rows(&root, std::slice::from_ref(&event)).unwrap();
        append_coverage_settlement_rows(&root, &[event]).unwrap();

        let text = fs::read_to_string(root.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE)).unwrap();
        let lines = text.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2, "{text}");
        let header = lines[0];
        for field in [
            "schema_version",
            "window_id",
            "phase",
            "model_version",
            "observation_price",
            "upper_p50_bps",
            "upper_p80_bps",
            "upper_p95_bps",
            "lower_p50_bps",
            "lower_p80_bps",
            "lower_p95_bps",
            "max_up_bps",
            "max_down_bps",
            "max_up_offset_ms",
            "max_down_offset_ms",
            "first_material_side",
            "p80_coverage_status",
            "p80_breach_sides",
            "upper_bucket",
            "lower_bucket",
            "interpretation",
            "actionable",
        ] {
            assert!(header.split(',').any(|candidate| candidate == field));
        }
        let row = lines[1];
        assert_eq!(
            split_csv_line(row).len(),
            header.split(',').count(),
            "misaligned coverage settlement row: {row}"
        );
        for expected in [
            "ten-minute-path-risk-coverage-settlement.v2",
            "window-coverage",
            "path-risk-test.v1",
            "65000.00000000",
            "4.20000000",
            "8.40000000",
            "13.00000000",
            "3.80000000",
            "7.90000000",
            "12.50000000",
            "8.00000000",
            "3.00000000",
            "upper",
            "within_p80",
            "none",
            "within_p50",
            "coverage_not_accuracy",
            "false",
        ] {
            assert!(row.contains(expected), "missing {expected}: {row}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn coverage_settlement_v2_records_each_p80_breach_side() {
        let root = std::env::temp_dir().join(format!(
            "path-risk-coverage-v2-breaches-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let cases = [
            ("within", 8.0, 3.0, "within_p80", "none"),
            ("upper", 9.0, 3.0, "breached_p80", "upper"),
            ("lower", 8.0, 8.0, "breached_p80", "lower"),
            ("both", 9.0, 8.0, "breached_p80", "both"),
        ];
        let events = cases
            .iter()
            .map(|(window, max_up, max_down, _, _)| {
                let mut event = settled_event();
                event.window_id = (*window).into();
                let settlement = event
                    .phases
                    .get_mut(&PathRiskPhase::Seconds120)
                    .and_then(|phase| phase.settlement.as_mut())
                    .unwrap();
                settlement.max_up_bps = *max_up;
                settlement.max_down_bps = *max_down;
                event
            })
            .collect::<Vec<_>>();

        append_coverage_settlement_rows(&root, &events).unwrap();

        let text = fs::read_to_string(root.join(PATH_RISK_COVERAGE_SETTLEMENTS_FILE)).unwrap();
        let mut lines = text.lines();
        let header = lines.next().unwrap();
        let indexes = csv_indexes(header);
        let rows = lines
            .map(|line| split_csv_line(line))
            .map(|fields| {
                (
                    csv_field(&fields, &indexes, "window_id")
                        .unwrap()
                        .to_string(),
                    (
                        csv_field(&fields, &indexes, "p80_coverage_status")
                            .unwrap()
                            .to_string(),
                        csv_field(&fields, &indexes, "p80_breach_sides")
                            .unwrap()
                            .to_string(),
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>();
        for (window, _, _, status, sides) in cases {
            assert_eq!(
                rows.get(window),
                Some(&(status.to_string(), sides.to_string())),
                "{window}: {text}"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    fn settled_event() -> PathRiskRuntimeEvent {
        let distribution: PathDistributionPrediction = serde_json::from_value(json!({
            "model_version": "path-risk-test.v1",
            "phase": "seconds120",
            "material_move_bps": 4.0,
            "upper_excursion": {"p50": 4.2, "p80": 8.4, "p95": 13.0},
            "lower_excursion": {"p50": 3.8, "p80": 7.9, "p95": 12.5},
            "upper_time": {"p50": 80000.0, "p80": 160000.0, "p95": 250000.0},
            "lower_time": {"p50": 90000.0, "p80": 170000.0, "p95": 260000.0},
            "upper_touch": {"barriers_bps": [4.0], "probabilities": [0.4]},
            "lower_touch": {"barriers_bps": [4.0], "probabilities": [0.35]},
            "first_upper_probability": 0.4,
            "first_lower_probability": 0.35,
            "neither_probability": 0.25,
            "actionable": false
        }))
        .unwrap();
        let phase = PathRiskRuntimePhaseState {
            phase: PathRiskPhase::Seconds120,
            lifecycle: PathRiskLiveLifecycle::Settled,
            scheduled_observation_ms: 2_000_000_120_000,
            prediction: Some(PathRiskRuntimePrediction {
                scheduled_observation_ms: 2_000_000_120_000,
                predicted_at_ms: 2_000_000_120_500,
                snapshot_time_ms: 2_000_000_119_900,
                snapshot_age_ms: 100,
                observation_id: "observation-120".into(),
                observation_price: 65_000.0,
                distribution,
                actionable: false,
            }),
            settlement: Some(PathRiskRuntimeSettlement {
                settled_at_ms: 2_000_000_600_000,
                max_up_bps: 8.0,
                max_down_bps: 3.0,
                max_up_offset_ms: 70_000,
                max_down_offset_ms: 140_000,
                first_material_side: "upper".into(),
                upper_p50_covered: false,
                upper_p80_covered: true,
                upper_p95_covered: true,
                lower_p50_covered: true,
                lower_p80_covered: true,
                lower_p95_covered: true,
                actionable: false,
            }),
            reason: None,
            actionable: false,
        };
        PathRiskRuntimeEvent {
            schema_version: PATH_RISK_RUNTIME_SCHEMA_VERSION.into(),
            window_id: "window-coverage".into(),
            anchor_sample_time_ms: 2_000_000_000_500,
            window_start_ms: 2_000_000_000_000,
            target_settlement_ms: 2_000_000_600_000,
            phases: BTreeMap::from([(PathRiskPhase::Seconds120, phase)]),
            actionable: false,
        }
    }
}
