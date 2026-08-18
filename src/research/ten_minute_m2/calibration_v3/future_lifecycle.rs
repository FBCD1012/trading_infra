use super::*;

use super::future_support::{
    append_future_events, future_identity_hash, load_m3_v3_calibration_artifact,
    persist_future_state_and_report, validate_future_identity, validate_future_requirements,
};
use trading_infra::process_lock::ExclusiveSentinelLock;

pub fn initialize_m3_v3_future_oos(
    candidate_dir: &Path,
    source_v2_dir: &Path,
    output_dir: &Path,
    requirements: &M3V3FutureRequirements,
) -> anyhow::Result<M3V3FutureUpdateResult> {
    validate_future_requirements(requirements)?;
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M3 v3 future OOS output directory is not empty"
    );
    let artifact = load_m3_v3_calibration_artifact(candidate_dir)?;
    let source = load_m2_future_state(source_v2_dir)?;
    ensure!(
        source.identity.identity_sha256 == artifact.source_identity_sha256,
        "M3 v3 calibrator/source identity mismatch"
    );
    let source_model = source
        .identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .context("M3 v3 source identity has no M3 model")?;
    ensure!(
        source_model.model_version == artifact.source_model_version,
        "M3 v3 calibrator/source model mismatch"
    );
    let mut identity = M3V3FutureIdentity {
        schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: String::new(),
        source_v2_dir: source_v2_dir.to_path_buf(),
        source_identity_sha256: source.identity.identity_sha256,
        source_model_version: source_model.model_version.clone(),
        frozen_cutoff_ms: artifact.frozen_cutoff_ms,
        calibrator: artifact,
        requirements: requirements.clone(),
        actionable: false,
    };
    identity.identity_sha256 = future_identity_hash(&identity)?;
    validate_future_identity(&identity)?;
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    let events_path = output_dir.join(M3_V3_FUTURE_EVENTS_FILE);
    let mut events_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&events_path)
        .with_context(|| format!("failed to create {}", events_path.display()))?;
    writeln!(events_file, "{M3_V3_EVENT_HEADER}")?;
    events_file.sync_all()?;
    let state = M3V3FutureState {
        schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
        identity: identity.clone(),
        events: Vec::new(),
        actionable: false,
    };
    let report = build_m3_v3_future_report(&state)?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_FUTURE_IDENTITY_FILE),
        &identity,
    )?;
    persist_future_state_and_report(output_dir, &state, &report)?;
    Ok(M3V3FutureUpdateResult {
        added_events: 0,
        state,
        report,
    })
}

pub fn load_m3_v3_future_state(output_dir: &Path) -> anyhow::Result<M3V3FutureState> {
    let path = output_dir.join(M3_V3_FUTURE_STATE_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let state: M3V3FutureState = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M3 v3 future state {}", path.display()))?;
    ensure!(
        state.schema_version == M3_V3_FUTURE_SCHEMA_VERSION && !state.actionable,
        "unsupported or actionable M3 v3 future state"
    );
    validate_future_identity(&state.identity)?;
    ensure!(
        state.events.iter().all(|event| {
            !event.actionable
                && event.target_settlement_ms > state.identity.frozen_cutoff_ms
                && event.model_version == state.identity.source_model_version
        }),
        "M3 v3 future state contains an invalid event"
    );
    Ok(state)
}

pub fn load_m3_v3_future_report(output_dir: &Path) -> anyhow::Result<M3V3FutureReport> {
    let path = output_dir.join(M3_V3_FUTURE_REPORT_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let report: M3V3FutureReport = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M3 v3 future report {}", path.display()))?;
    ensure!(
        report.schema_version == M3_V3_FUTURE_SCHEMA_VERSION && !report.actionable,
        "unsupported or actionable M3 v3 future report"
    );
    Ok(report)
}

pub fn update_m3_v3_future_oos(output_dir: &Path) -> anyhow::Result<M3V3FutureUpdateResult> {
    let _lock = ExclusiveSentinelLock::acquire(
        &output_dir.join(M3_V3_FUTURE_LOCK_FILE),
        "M3 v3 future update is already running",
    )?;
    let mut state = load_m3_v3_future_state(output_dir)?;
    let source = load_m2_future_state(&state.identity.source_v2_dir)?;
    ensure!(
        source.identity.identity_sha256 == state.identity.source_identity_sha256,
        "M3 v3 future source identity changed"
    );
    let existing = state
        .events
        .iter()
        .map(|event| event.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    let mut staged = BTreeSet::new();
    let mut additions = Vec::new();
    for event in source.events.into_iter().filter(|event| {
        event.candidate == M2Candidate::M3DistanceShadow
            && event.target_settlement_ms > state.identity.frozen_cutoff_ms
    }) {
        ensure!(
            event.model_version == state.identity.source_model_version,
            "M3 v3 future source model version mismatch"
        );
        ensure!(
            !event.actionable
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability),
            "M3 v3 future source event is invalid"
        );
        if existing.contains(event.event_cluster_id.as_str()) {
            continue;
        }
        ensure!(
            staged.insert(event.event_cluster_id.clone()),
            "M3 v3 future source contains a duplicate event"
        );
        additions.push(M3V3FutureEvent {
            event_cluster_id: event.event_cluster_id,
            model_version: event.model_version,
            observation_time_ms: event.observation_time_ms,
            target_settlement_ms: event.target_settlement_ms,
            raw_up_probability: event.up_probability,
            calibrated_up_probability: calibrate_m3_probability(
                &state.identity.calibrator.parameters,
                event.up_probability,
            )?,
            actual_up: event.actual_up,
            session: event.session,
            volatility_regime: event.volatility_regime,
            actionable: false,
        });
    }
    additions.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    append_future_events(output_dir, &additions)?;
    let added_events = additions.len();
    state.events.extend(additions);
    state.events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let report = build_m3_v3_future_report(&state)?;
    persist_future_state_and_report(output_dir, &state, &report)?;
    Ok(M3V3FutureUpdateResult {
        added_events,
        state,
        report,
    })
}
