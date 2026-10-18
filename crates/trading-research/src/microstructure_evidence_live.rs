use crate::descriptive_market_state::{DescriptiveMarketStateV1, derive};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use trading_core::microstructure_evidence::MicrostructureEvidenceV1;
use trading_infra::{
    process_lock::AdvisoryFileLock,
    storage::{
        atomic_file::{self, Durability, WritePolicy},
        atomic_json,
    },
};

pub const PROTOCOL: &str = "microstructure_evidence_live_sidecar.v1";
const RECORD_PROTOCOL: &str = "microstructure_evidence_live_record.v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveScanSummary {
    pub discovered: usize,
    pub emitted: usize,
    pub existing: usize,
}

#[derive(Clone, Debug)]
struct Candidate {
    input_path: PathBuf,
    input_sha256: String,
    evidence: MicrostructureEvidenceV1,
    state: DescriptiveMarketStateV1,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct SidecarIdentity {
    schema_version: String,
    input_root: String,
    evidence_protocol: String,
    state_protocol: String,
    future_oos: bool,
    actionable: bool,
    modifies_model_probability: bool,
    owns_upstream_collectors: bool,
}

pub struct LiveEvidenceSidecar {
    input: PathBuf,
    output: PathBuf,
    _lock: AdvisoryFileLock,
    records: BTreeMap<i64, String>,
    last_scan: Option<LiveScanSummary>,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn pretty<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn sync_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn record_paths(root: &Path, as_of_ms: i64) -> (PathBuf, PathBuf, PathBuf) {
    let directory = root.join("records").join(as_of_ms.to_string());
    (
        directory.join("evidence.json"),
        directory.join("state.json"),
        directory.join("manifest.json"),
    )
}

impl LiveEvidenceSidecar {
    pub fn open(input: &Path, output: &Path) -> Result<Self> {
        ensure!(input.is_dir(), "LIVE_EVIDENCE_INPUT_DIRECTORY");
        let input = fs::canonicalize(input)?;
        fs::create_dir_all(output)?;
        let output = fs::canonicalize(output)?;
        ensure!(input != output, "LIVE_EVIDENCE_ROOT_COLLISION");
        fs::create_dir_all(output.join("records"))?;
        let lock = AdvisoryFileLock::acquire(
            &output.join("runtime.lock"),
            "microstructure evidence sidecar already running",
        )?;
        let identity = SidecarIdentity {
            schema_version: PROTOCOL.into(),
            input_root: input.to_string_lossy().into_owned(),
            evidence_protocol: trading_core::microstructure_evidence::PROTOCOL.into(),
            state_protocol: crate::descriptive_market_state::PROTOCOL.into(),
            future_oos: false,
            actionable: false,
            modifies_model_probability: false,
            owns_upstream_collectors: false,
        };
        let identity_path = output.join("identity.json");
        if identity_path.exists() {
            let saved: SidecarIdentity = atomic_json::read(&identity_path)?;
            ensure!(saved == identity, "LIVE_EVIDENCE_IDENTITY_CHANGED");
        } else {
            atomic_file::write_bytes(
                &identity_path,
                &pretty(&identity)?,
                WritePolicy::RejectExisting,
                Durability::FileAndParentSync,
            )?;
        }
        let records = Self::load_records(&output)?;
        Ok(Self {
            input,
            output,
            _lock: lock,
            records,
            last_scan: None,
        })
    }

    fn load_records(output: &Path) -> Result<BTreeMap<i64, String>> {
        let records_root = output.join("records");
        let mut records = BTreeMap::new();
        for entry in fs::read_dir(&records_root)? {
            let entry = entry?;
            ensure!(entry.file_type()?.is_dir(), "LIVE_EVIDENCE_RECORD_ENTRY");
            let name = entry.file_name();
            let name = name.to_str().context("LIVE_EVIDENCE_RECORD_NAME")?;
            ensure!(!name.starts_with('.'), "LIVE_EVIDENCE_STAGING_PRESENT");
            let as_of_ms = name.parse::<i64>().context("LIVE_EVIDENCE_RECORD_NAME")?;
            let (evidence_path, state_path, manifest_path) = record_paths(output, as_of_ms);
            let evidence_bytes = fs::read(&evidence_path)?;
            let state_bytes = fs::read(&state_path)?;
            let evidence: MicrostructureEvidenceV1 = serde_json::from_slice(&evidence_bytes)?;
            let state: DescriptiveMarketStateV1 = serde_json::from_slice(&state_bytes)?;
            let manifest: Value = serde_json::from_slice(&fs::read(manifest_path)?)?;
            evidence.validate()?;
            ensure!(
                evidence.as_of_ms == as_of_ms
                    && state == derive(&evidence)?
                    && manifest["schema_version"] == RECORD_PROTOCOL
                    && manifest["as_of_ms"] == as_of_ms
                    && manifest["evidence_identity_sha256"] == evidence.identity_sha256
                    && manifest["files_sha256"]["evidence.json"] == hash(&evidence_bytes)
                    && manifest["files_sha256"]["state.json"] == hash(&state_bytes),
                "LIVE_EVIDENCE_RECORD_INVALID"
            );
            ensure!(
                records.insert(as_of_ms, evidence.identity_sha256).is_none(),
                "LIVE_EVIDENCE_DUPLICATE_RECORD"
            );
        }
        Ok(records)
    }

    fn candidates(&self) -> Result<Vec<Candidate>> {
        let mut paths = fs::read_dir(&self.input)?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|value| value == "json")
            })
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        paths.sort();
        let mut candidates = Vec::new();
        let mut as_ofs = BTreeSet::new();
        for input_path in paths {
            let bytes = fs::read(&input_path)?;
            let evidence: MicrostructureEvidenceV1 = serde_json::from_slice(&bytes)
                .with_context(|| format!("LIVE_EVIDENCE_INPUT_PARSE:{}", input_path.display()))?;
            evidence.validate()?;
            let name_as_of = input_path
                .file_stem()
                .and_then(|name| name.to_str())
                .context("LIVE_EVIDENCE_INPUT_NAME")?
                .parse::<i64>()
                .context("LIVE_EVIDENCE_INPUT_NAME")?;
            ensure!(
                name_as_of == evidence.as_of_ms,
                "LIVE_EVIDENCE_INPUT_AS_OF_MISMATCH"
            );
            ensure!(
                as_ofs.insert(evidence.as_of_ms),
                "LIVE_EVIDENCE_DUPLICATE_INPUT_AS_OF"
            );
            candidates.push(Candidate {
                input_path,
                input_sha256: hash(&bytes),
                state: derive(&evidence)?,
                evidence,
            });
        }
        candidates.sort_by_key(|candidate| candidate.evidence.as_of_ms);
        Ok(candidates)
    }

    fn publish(&self, candidate: &Candidate) -> Result<()> {
        let as_of_ms = candidate.evidence.as_of_ms;
        let records_root = self.output.join("records");
        let final_directory = records_root.join(as_of_ms.to_string());
        ensure!(
            !final_directory.exists(),
            "LIVE_EVIDENCE_RECORD_ALREADY_EXISTS"
        );
        let staging = records_root.join(format!(".{as_of_ms}.{}.staging", std::process::id()));
        ensure!(!staging.exists(), "LIVE_EVIDENCE_STAGING_EXISTS");
        fs::create_dir(&staging)?;
        let result = (|| -> Result<()> {
            let evidence_bytes = pretty(&candidate.evidence)?;
            let state_bytes = pretty(&candidate.state)?;
            sync_new(&staging.join("evidence.json"), &evidence_bytes)?;
            sync_new(&staging.join("state.json"), &state_bytes)?;
            let manifest = json!({
                "schema_version": RECORD_PROTOCOL,
                "as_of_ms": as_of_ms,
                "evidence_identity_sha256": candidate.evidence.identity_sha256,
                "source": candidate.input_path,
                "source_sha256": candidate.input_sha256,
                "files_sha256": {
                    "evidence.json": hash(&evidence_bytes),
                    "state.json": hash(&state_bytes)
                },
                "future_oos": false,
                "actionable": false,
                "probability_changed": false
            });
            sync_new(&staging.join("manifest.json"), &pretty(&manifest)?)?;
            fs::File::open(&staging)?.sync_all()?;
            fs::rename(&staging, &final_directory)?;
            fs::File::open(&records_root)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() && staging.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        result
    }

    fn save_status(&self, now_ms: i64, status: &str, emitted: usize) -> Result<()> {
        ensure!(now_ms > 0, "LIVE_EVIDENCE_STATUS_CLOCK");
        let latest = self.records.last_key_value();
        let checkpoint = json!({
            "schema_version": PROTOCOL,
            "records": self.records,
            "latest_as_of_ms": latest.map(|(as_of, _)| *as_of),
            "latest_evidence_identity_sha256": latest.map(|(_, identity)| identity),
            "future_oos": false,
            "actionable": false
        });
        atomic_json::write_pretty_fully_durable(&self.output.join("checkpoint.json"), &checkpoint)?;
        let report = json!({
            "schema_version": PROTOCOL,
            "runtime_status": status,
            "updated_at_ms": now_ms,
            "input_files": self.last_scan.as_ref().map(|scan| scan.discovered).unwrap_or(0),
            "records": self.records.len(),
            "new_records": emitted,
            "latest_as_of_ms": latest.map(|(as_of, _)| *as_of),
            "latest_evidence_identity_sha256": latest.map(|(_, identity)| identity),
            "future_oos": false,
            "actionable": false,
            "probability_changed": false,
            "owns_upstream_collectors": false
        });
        atomic_json::write_pretty_fully_durable(&self.output.join("report.json"), &report)?;
        Ok(())
    }

    pub fn scan_once(&mut self, now_ms: i64) -> Result<LiveScanSummary> {
        ensure!(now_ms > 0, "LIVE_EVIDENCE_SCAN_CLOCK");
        let candidates = self.candidates()?;
        for candidate in &candidates {
            if let Some(existing) = self.records.get(&candidate.evidence.as_of_ms) {
                ensure!(
                    existing == &candidate.evidence.identity_sha256,
                    "LIVE_EVIDENCE_IDENTITY_CONFLICT"
                );
            }
        }
        let mut emitted = 0;
        let mut existing = 0;
        for candidate in &candidates {
            let as_of_ms = candidate.evidence.as_of_ms;
            if self.records.contains_key(&as_of_ms) {
                existing += 1;
                continue;
            }
            self.publish(candidate)?;
            self.records
                .insert(as_of_ms, candidate.evidence.identity_sha256.clone());
            emitted += 1;
        }
        let summary = LiveScanSummary {
            discovered: candidates.len(),
            emitted,
            existing,
        };
        self.last_scan = Some(summary.clone());
        self.save_status(now_ms, "RUNNING", emitted)?;
        Ok(summary)
    }

    pub fn shutdown(&mut self, now_ms: i64) -> Result<()> {
        self.save_status(now_ms, "STOPPED", 0)
    }
}
