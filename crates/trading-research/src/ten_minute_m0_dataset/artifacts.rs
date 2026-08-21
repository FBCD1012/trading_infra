use super::*;

use super::microstructure::{parse_required, visit_csv};
use super::sqlite_reconciliation::required_csv;

pub fn write_m0_dataset_artifacts(
    output_parent: &Path,
    input: &M0DatasetArtifactsInputV1,
) -> anyhow::Result<M0DatasetBuildResultV1> {
    ensure!(valid_dataset_id(&input.dataset_id), "invalid M0 dataset id");
    ensure!(
        input
            .core_snapshot
            .accepted
            .windows(2)
            .all(|rows| canonical_core_key(&rows[0]) <= canonical_core_key(&rows[1])),
        "M0 core rows are not canonically sorted"
    );
    let mut microstructure = input.microstructure.clone();
    microstructure.sort_by(|left, right| {
        left.sample_time_ms
            .cmp(&right.sample_time_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let microstructure_source_protocols = microstructure
        .iter()
        .map(|row| row.source_protocol.clone())
        .collect::<BTreeSet<_>>();
    ensure!(
        microstructure_source_protocols.len() <= 1,
        "M0 dataset cannot mix microstructure source protocols"
    );
    fs::create_dir_all(output_parent).with_context(|| {
        format!(
            "failed to create M0 dataset parent {}",
            output_parent.display()
        )
    })?;
    let sequence = DATASET_STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let staging = output_parent.join(format!(
        ".{}.tmp.{}.{}",
        input.dataset_id,
        std::process::id(),
        sequence
    ));
    fs::create_dir(&staging)
        .with_context(|| format!("failed to create M0 staging {}", staging.display()))?;
    let final_dir = output_parent.join(&input.dataset_id);
    let result = (|| -> anyhow::Result<M0DatasetBuildResultV1> {
        let core_bytes = render_core_csv(&input.core_snapshot.accepted)?;
        let micro_bytes = render_microstructure_csv(&microstructure)?;
        let joined_bytes = render_joined_csv(&input.core_snapshot.accepted, &microstructure)?;
        let rejected_bytes = render_rejected_csv(&input.core_snapshot.rejected)?;
        let audit = M0DatasetAuditArtifactV1 {
            schema_version: "ten_minute_m0_dataset_audit.v1".to_string(),
            dataset_id: input.dataset_id.clone(),
            cutoff_ms: input.core_snapshot.cutoff_ms,
            accepted_core: input.core_snapshot.accepted.len(),
            rejected_core: input.core_snapshot.rejected.len(),
            enhanced_rows: microstructure.len(),
            microstructure_source_protocols,
            feature_audit: input.feature_audit.clone(),
            reconciliation: input.reconciliation.clone(),
        };
        let audit_bytes = pretty_json_bytes(&audit)?;
        let files = [
            ("core.csv", core_bytes),
            ("microstructure.csv", micro_bytes),
            ("joined.csv", joined_bytes),
            ("rejected.csv", rejected_bytes),
            ("audit.json", audit_bytes),
        ];
        let mut hashes = BTreeMap::new();
        for (name, bytes) in &files {
            write_bytes(
                &staging.join(name),
                bytes,
                WritePolicy::RejectExisting,
                Durability::FileSync,
            )?;
            hashes.insert((*name).to_string(), sha256_hex(bytes));
        }
        let manifest = M0DatasetManifestV1 {
            schema_version: "ten_minute_m0_dataset_manifest.v1".to_string(),
            dataset_id: input.dataset_id.clone(),
            cutoff_ms: input.core_snapshot.cutoff_ms,
            high_water: input.core_snapshot.high_water,
            core_rows: input.core_snapshot.accepted.len(),
            rejected_rows: input.core_snapshot.rejected.len(),
            microstructure_rows: microstructure.len(),
            files_sha256: hashes,
        };
        let manifest_bytes = pretty_json_bytes(&manifest)?;
        write_bytes(
            &staging.join("manifest.json"),
            &manifest_bytes,
            WritePolicy::RejectExisting,
            Durability::FileSync,
        )?;
        verify_dataset_directory(&staging, &manifest)?;

        if final_dir.exists() {
            if directories_match(&staging, &final_dir)? {
                fs::remove_dir_all(&staging)?;
                return Ok(M0DatasetBuildResultV1 {
                    output_dir: final_dir,
                    manifest,
                });
            }
            anyhow::bail!(
                "M0 dataset {} already exists with different content",
                final_dir.display()
            );
        }
        fs::rename(&staging, &final_dir).with_context(|| {
            format!(
                "failed to finalize M0 dataset {} -> {}",
                staging.display(),
                final_dir.display()
            )
        })?;
        verify_dataset_directory(&final_dir, &manifest)?;
        Ok(M0DatasetBuildResultV1 {
            output_dir: final_dir,
            manifest,
        })
    })();
    if result.is_err() && staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

pub fn load_verified_m0_dataset(path: &Path) -> anyhow::Result<M0VerifiedDatasetV1> {
    let manifest_path = path.join("manifest.json");
    let manifest: M0DatasetManifestV1 = serde_json::from_slice(
        &fs::read(&manifest_path)
            .with_context(|| format!("failed to read M0 manifest {}", manifest_path.display()))?,
    )
    .with_context(|| format!("failed to decode M0 manifest {}", manifest_path.display()))?;
    ensure!(
        manifest.schema_version == "ten_minute_m0_dataset_manifest.v1",
        "unsupported M0 dataset manifest schema"
    );
    ensure!(
        path.file_name().and_then(|value| value.to_str()) == Some(manifest.dataset_id.as_str()),
        "M0 dataset directory does not match manifest identity"
    );
    verify_dataset_directory(path, &manifest)?;

    let audit_path = path.join("audit.json");
    let audit: M0DatasetAuditArtifactV1 = serde_json::from_slice(
        &fs::read(&audit_path)
            .with_context(|| format!("failed to read M0 audit {}", audit_path.display()))?,
    )
    .with_context(|| format!("failed to decode M0 audit {}", audit_path.display()))?;
    ensure!(
        audit.schema_version == "ten_minute_m0_dataset_audit.v1"
            && audit.dataset_id == manifest.dataset_id
            && audit.cutoff_ms == manifest.cutoff_ms,
        "M0 dataset audit identity mismatch"
    );
    ensure!(
        audit.accepted_core == manifest.core_rows
            && audit.rejected_core == manifest.rejected_rows
            && audit.enhanced_rows == manifest.microstructure_rows
            && audit.feature_audit.observations == (manifest.core_rows * 60 / 100).max(1),
        "M0 dataset audit counts do not match manifest"
    );
    ensure!(
        audit.microstructure_source_protocols.len() <= 1,
        "M0 dataset audit mixes microstructure source protocols"
    );
    ensure!(
        audit.reconciliation.conflicts.is_empty()
            && audit.reconciliation.csv_only == 0
            && audit.reconciliation.sqlite_only == 0,
        "M0 dataset label reconciliation is not clean"
    );

    let mut core = Vec::with_capacity(manifest.core_rows);
    visit_csv(&path.join("core.csv"), |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        let context_json = required_csv(get("context_json"))?;
        core.push(M0CoreRowV1 {
            schema_version: required_csv(get("schema_version"))?.to_string(),
            settlement_id: required_csv(get("settlement_id"))?.to_string(),
            event_cluster_id: required_csv(get("event_cluster_id"))?.to_string(),
            sample_id: required_csv(get("sample_id"))?.to_string(),
            window_start_ms: parse_required(get("window_start_ms"), "window_start_ms")?,
            sample_time_ms: parse_required(get("sample_time_ms"), "sample_time_ms")?,
            target_ms: parse_required(get("target_ms"), "target_ms")?,
            evidence_ts_ms: parse_required(get("evidence_ts_ms"), "evidence_ts_ms")?,
            settlement_lag_ms: parse_required(get("settlement_lag_ms"), "settlement_lag_ms")?,
            settlement_source: required_csv(get("settlement_source"))?.to_string(),
            entry_price: parse_required(get("entry_price"), "entry_price")?,
            strike_price: parse_required(get("strike_price"), "strike_price")?,
            settlement_price: parse_required(get("settlement_price"), "settlement_price")?,
            actual_up: parse_required(get("actual_up"), "actual_up")?,
            flat: parse_required(get("flat"), "flat")?,
            raw_structural_up_probability: parse_required(
                get("raw_structural_up_probability"),
                "raw_structural_up_probability",
            )?,
            feature_version: required_csv(get("feature_version"))?.to_string(),
            protocol_hash: required_csv(get("protocol_hash"))?.to_string(),
            feature_context: serde_json::from_str(context_json)
                .context("invalid M0 core context JSON")?,
        });
        Ok(())
    })?;
    ensure!(
        core.len() == manifest.core_rows,
        "M0 core row count mismatch"
    );
    ensure!(
        core.windows(2)
            .all(|rows| canonical_core_key(&rows[0]) < canonical_core_key(&rows[1])),
        "M0 core rows are not strictly canonical"
    );
    for row in &core {
        ensure!(
            row.schema_version == "ten_minute_m0_core.v1"
                && row.target_ms.saturating_sub(row.window_start_ms) == TEN_MINUTE_MS
                && (0..ONE_MINUTE_MS)
                    .contains(&row.sample_time_ms.saturating_sub(row.window_start_ms))
                && row.feature_context.generated_at_ms == row.sample_time_ms
                && row.actual_up.is_finite()
                && (row.actual_up == 0.0 || row.actual_up == 1.0)
                && row.raw_structural_up_probability.is_finite()
                && (0.0..=1.0).contains(&row.raw_structural_up_probability),
            "invalid canonical M0 core row {}",
            row.event_cluster_id
        );
        build_m0_internal_input(&row.feature_context)
            .with_context(|| format!("invalid M0 feature context {}", row.event_cluster_id))?;
    }

    let mut eligible_internal_features = BTreeSet::new();
    for feature in M0InternalFeature::ALL {
        match audit.feature_audit.features.get(feature.name()) {
            Some(quality) if quality.eligible => {
                eligible_internal_features.insert(feature);
            }
            Some(_) if !feature.is_categorical() => {}
            None if feature.is_categorical() => {}
            None => anyhow::bail!("M0 feature audit is missing {}", feature.name()),
            _ => {}
        }
    }

    Ok(M0VerifiedDatasetV1 {
        core,
        audit,
        manifest,
        eligible_internal_features,
    })
}

fn render_core_csv(rows: &[M0CoreRowV1]) -> anyhow::Result<Vec<u8>> {
    const HEADER: &str = "schema_version,settlement_id,event_cluster_id,sample_id,window_start_ms,sample_time_ms,target_ms,evidence_ts_ms,settlement_lag_ms,settlement_source,entry_price,strike_price,settlement_price,actual_up,flat,raw_structural_up_probability,feature_version,protocol_hash,context_json";
    let mut output = String::from(HEADER);
    output.push('\n');
    for row in rows {
        let context = serde_json::to_string(&row.feature_context)?;
        let fields = vec![
            row.schema_version.clone(),
            row.settlement_id.clone(),
            row.event_cluster_id.clone(),
            row.sample_id.clone(),
            row.window_start_ms.to_string(),
            row.sample_time_ms.to_string(),
            row.target_ms.to_string(),
            row.evidence_ts_ms.to_string(),
            row.settlement_lag_ms.to_string(),
            row.settlement_source.clone(),
            row.entry_price.to_string(),
            row.strike_price.to_string(),
            row.settlement_price.to_string(),
            row.actual_up.to_string(),
            row.flat.to_string(),
            row.raw_structural_up_probability.to_string(),
            row.feature_version.clone(),
            row.protocol_hash.clone(),
            context,
        ];
        push_csv_row(&mut output, &fields);
    }
    Ok(output.into_bytes())
}

fn render_microstructure_csv(rows: &[M0MicrostructureRowV1]) -> anyhow::Result<Vec<u8>> {
    let mut output = String::from(
        "schema_version,source_protocol,event_cluster_id,sample_time_ms,future_rows_excluded,windows_json\n",
    );
    for row in rows {
        push_csv_row(
            &mut output,
            &[
                row.schema_version.clone(),
                row.source_protocol.clone(),
                row.event_cluster_id.clone(),
                row.sample_time_ms.to_string(),
                row.future_rows_excluded.to_string(),
                serde_json::to_string(&row.windows)?,
            ],
        );
    }
    Ok(output.into_bytes())
}

fn render_joined_csv(
    core: &[M0CoreRowV1],
    microstructure: &[M0MicrostructureRowV1],
) -> anyhow::Result<Vec<u8>> {
    let micro_by_event = microstructure
        .iter()
        .map(|row| (row.event_cluster_id.as_str(), row))
        .collect::<BTreeMap<_, _>>();
    let mut output = String::from(
        "schema_version,event_cluster_id,sample_time_ms,target_ms,actual_up,raw_structural_up_probability,microstructure_available,microstructure_source_protocol,microstructure_windows_json\n",
    );
    for row in core {
        let micro = micro_by_event.get(row.event_cluster_id.as_str());
        push_csv_row(
            &mut output,
            &[
                "ten_minute_m0_joined.v1".to_string(),
                row.event_cluster_id.clone(),
                row.sample_time_ms.to_string(),
                row.target_ms.to_string(),
                row.actual_up.to_string(),
                row.raw_structural_up_probability.to_string(),
                micro.is_some().to_string(),
                micro
                    .map(|value| value.source_protocol.clone())
                    .unwrap_or_default(),
                micro
                    .map(|value| serde_json::to_string(&value.windows))
                    .transpose()?
                    .unwrap_or_default(),
            ],
        );
    }
    Ok(output.into_bytes())
}

fn render_rejected_csv(rows: &[M0RejectedRowV1]) -> anyhow::Result<Vec<u8>> {
    let mut rows = rows.to_vec();
    rows.sort_by(|left, right| left.settlement_id.cmp(&right.settlement_id));
    let mut output = String::from("settlement_id,event_cluster_id,reason,detail\n");
    for row in rows {
        let reason = serde_json::to_value(row.reason)?
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        push_csv_row(
            &mut output,
            &[
                row.settlement_id,
                row.event_cluster_id.unwrap_or_default(),
                reason,
                row.detail,
            ],
        );
    }
    Ok(output.into_bytes())
}

fn push_csv_row(output: &mut String, fields: &[String]) {
    output.push_str(
        &fields
            .iter()
            .map(|field| trading_infra::storage::csv::escape_field(field))
            .collect::<Vec<_>>()
            .join(","),
    );
    output.push('\n');
}

fn pretty_json_bytes<T: Serialize>(value: &T) -> anyhow::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn verify_dataset_directory(path: &Path, manifest: &M0DatasetManifestV1) -> anyhow::Result<()> {
    for (name, expected) in &manifest.files_sha256 {
        let bytes = fs::read(path.join(name))?;
        ensure!(
            sha256_hex(&bytes) == *expected,
            "M0 dataset hash mismatch for {name}"
        );
    }
    ensure!(
        path.join("manifest.json").is_file(),
        "M0 manifest is absent"
    );
    Ok(())
}

fn directories_match(left: &Path, right: &Path) -> anyhow::Result<bool> {
    for name in [
        "core.csv",
        "microstructure.csv",
        "joined.csv",
        "rejected.csv",
        "audit.json",
        "manifest.json",
    ] {
        if fs::read(left.join(name))? != fs::read(right.join(name))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn valid_dataset_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
        && value != "."
        && value != ".."
}

fn canonical_core_key(row: &M0CoreRowV1) -> (i64, &str, i64, &str) {
    (
        row.target_ms,
        row.event_cluster_id.as_str(),
        row.sample_time_ms,
        row.sample_id.as_str(),
    )
}
