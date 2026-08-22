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
