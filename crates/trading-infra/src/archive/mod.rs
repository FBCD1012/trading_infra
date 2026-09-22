mod bundle;
mod manifest;
mod safety;
mod transaction;

use std::path::Path;

use anyhow::Context;
use sha2::{Digest, Sha256};

pub use bundle::{create_and_verify, verify_directory};
pub use manifest::{ArchiveEvent, ArchiveManifest, FileRecord, VerifiedArchive};
pub use safety::{WriterProcess, assert_project_idle, quick_check_sqlite};
pub use transaction::MoveJournal;

pub fn hash_file(path: &Path) -> anyhow::Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("failed to hash {}", path.display()))?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

/// Read a single CSV from a checksum-verified public archive without extracting paths.
pub fn read_verified_csv_zip(path: &Path) -> anyhow::Result<(String, String)> {
    use anyhow::ensure;
    let checksum = std::fs::read_to_string(format!("{}.CHECKSUM", path.display()))?;
    let expected = checksum
        .split_whitespace()
        .next()
        .context("empty checksum")?;
    let actual = hash_file(path)?;
    ensure!(
        expected.len() == 64 && actual == expected,
        "archive checksum mismatch"
    );
    let canonical = path.canonicalize()?;
    let listing = std::process::Command::new("unzip")
        .args(["-Z1"])
        .arg(&canonical)
        .output()?;
    ensure!(listing.status.success(), "zip listing failed");
    let names = String::from_utf8(listing.stdout)?;
    let csvs = names
        .lines()
        .filter(|n| n.ends_with(".csv"))
        .collect::<Vec<_>>();
    ensure!(csvs.len() == 1, "archive must contain one CSV");
    let mut child = std::process::Command::new("unzip")
        .arg("-p")
        .arg(&canonical)
        .arg(csvs[0])
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    use std::io::Read;
    let mut data = Vec::new();
    child
        .stdout
        .take()
        .context("missing zip stdout")?
        .take(5_000_001)
        .read_to_end(&mut data)?;
    if data.len() > 5_000_000 {
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("CSV exceeds bounded archive budget");
    }
    ensure!(child.wait()?.success(), "zip CSV read failed");
    ensure!(hash_file(path)? == actual, "archive changed during read");
    Ok((String::from_utf8(data)?, actual))
}
