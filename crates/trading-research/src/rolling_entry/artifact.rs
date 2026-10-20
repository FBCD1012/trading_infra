use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};

pub const ARTIFACT_PROTOCOL: &str = "rolling_entry_backtest_artifact.v1";
const PAYLOAD_FILES: [&str; 6] = [
    "protocol.json",
    "dataset.json",
    "model.json",
    "predictions.json",
    "report.json",
    "evidence.json",
];

pub struct ArtifactPayload {
    pub protocol: Value,
    pub dataset: Value,
    pub models: Value,
    pub predictions: Value,
    pub report: Value,
    pub evidence: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ArtifactVerification {
    pub schema_version: String,
    pub files_sha256: BTreeMap<String, String>,
    pub verified: bool,
    pub future_oos: bool,
    pub actionable: bool,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn write_json(path: &Path, value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    fs::write(path, &bytes)?;
    fs::File::open(path)?.sync_all()?;
    Ok(bytes)
}

pub fn publish(output: &Path, payload: ArtifactPayload) -> Result<ArtifactVerification> {
    ensure!(!output.exists(), "ROLLING_ARTIFACT_IMMUTABLE_OUTPUT_EXISTS");
    let parent = output.parent().context("ROLLING_ARTIFACT_PARENT")?;
    fs::create_dir_all(parent)?;
    let name = output
        .file_name()
        .and_then(|name| name.to_str())
        .context("ROLLING_ARTIFACT_NAME")?;
    let staging = parent.join(format!(".{name}.{}.staging", std::process::id()));
    ensure!(!staging.exists(), "ROLLING_ARTIFACT_STAGING_EXISTS");
    fs::create_dir(&staging)?;
    let result = (|| -> Result<ArtifactVerification> {
        let values = [
            payload.protocol,
            payload.dataset,
            payload.models,
            payload.predictions,
            payload.report,
            payload.evidence,
        ];
        let mut hashes = BTreeMap::new();
        for (name, value) in PAYLOAD_FILES.into_iter().zip(values) {
            let bytes = write_json(&staging.join(name), &value)?;
            hashes.insert(name.to_string(), hash(&bytes));
        }
        let verification = ArtifactVerification {
            schema_version: ARTIFACT_PROTOCOL.into(),
            files_sha256: hashes,
            verified: true,
            future_oos: false,
            actionable: false,
        };
        let value = serde_json::to_value(&verification)?;
        write_json(&staging.join("verification.json"), &value)?;
        fs::File::open(&staging)?.sync_all()?;
        fs::rename(&staging, output)?;
        fs::File::open(parent)?.sync_all()?;
        verify(output)
    })();
    if result.is_err() && staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

pub fn verify(output: &Path) -> Result<ArtifactVerification> {
    let verification: ArtifactVerification =
        serde_json::from_slice(&fs::read(output.join("verification.json"))?)?;
    ensure!(
        verification.schema_version == ARTIFACT_PROTOCOL
            && verification.verified
            && !verification.future_oos
            && !verification.actionable
            && verification.files_sha256.len() == PAYLOAD_FILES.len(),
        "ROLLING_ARTIFACT_VERIFICATION_IDENTITY"
    );
    for name in PAYLOAD_FILES {
        let bytes = fs::read(output.join(name))?;
        ensure!(
            verification.files_sha256.get(name) == Some(&hash(&bytes)),
            "ROLLING_ARTIFACT_HASH_MISMATCH:{name}"
        );
    }
    let protocol: Value = serde_json::from_slice(&fs::read(output.join("protocol.json"))?)?;
    let report: Value = serde_json::from_slice(&fs::read(output.join("report.json"))?)?;
    ensure!(
        protocol["target"] == "entry_event_time+600000ms"
            && protocol["feature_cutoff"] == "window_start+181000ms"
            && protocol["embargo_ms"] == 600_000
            && protocol["future_oos"] == false
            && protocol["actionable"] == false
            && report["future_oos"] == false
            && report["actionable"] == false,
        "ROLLING_ARTIFACT_PROTOCOL_MISMATCH"
    );
    Ok(verification)
}
