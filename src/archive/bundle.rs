use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use sha2::{Digest, Sha256};
use tar::{Archive, Builder};

use super::{
    VerifiedArchive,
    inventory::hash_file,
    manifest::{ArchiveManifest, FileRecord},
};

pub(crate) fn create_and_verify(
    run_path: &Path,
    records: &[FileRecord],
    cancelled: &Arc<AtomicBool>,
) -> anyhow::Result<(PathBuf, String)> {
    let partial = run_path.join("research-generation.tar.gz.partial");
    let tarball = run_path.join("research-generation.tar.gz");
    let encoder = GzEncoder::new(File::create(&partial)?, Compression::fast());
    let mut builder = Builder::new(encoder);
    for record in records {
        let source = run_path.join("files").join(&record.source);
        let file = File::open(&source)?;
        let metadata = file.metadata()?;
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&metadata);
        header.set_cksum();
        builder
            .append_data(
                &mut header,
                Path::new("files").join(&record.source),
                InterruptibleReader {
                    inner: file,
                    cancelled: Arc::clone(cancelled),
                },
            )
            .with_context(|| format!("failed to archive {}", record.source))?;
    }
    builder.append_path_with_name(run_path.join("manifest.json"), Path::new("manifest.json"))?;
    builder.append_path_with_name(
        run_path.join("archive-event.json"),
        Path::new("archive-event.json"),
    )?;
    let encoder = builder.into_inner()?;
    encoder.finish()?.sync_all()?;

    verify_tarball(&partial, records)?;
    fs::rename(&partial, &tarball)?;
    let digest = hash_file(&tarball)?;
    Ok((tarball, digest))
}

struct InterruptibleReader {
    inner: File,
    cancelled: Arc<AtomicBool>,
}

impl Read for InterruptibleReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "archive interrupted",
            ));
        }
        self.inner.read(buffer)
    }
}

pub(crate) fn verify_directory(run_path: &Path) -> anyhow::Result<VerifiedArchive> {
    let manifest_path = run_path.join("manifest.json");
    let manifest: ArchiveManifest = serde_json::from_slice(
        &fs::read(&manifest_path)
            .with_context(|| format!("failed to read {}", manifest_path.display()))?,
    )
    .context("archive manifest is invalid")?;
    ensure!(
        manifest.schema_version == 1,
        "unsupported archive manifest schema {}",
        manifest.schema_version
    );
    ensure!(
        manifest.file_count == manifest.files.len()
            && manifest.total_bytes == manifest.files.iter().map(|file| file.size).sum::<u64>(),
        "archive manifest totals do not match file records"
    );
    let tarball = run_path.join("research-generation.tar.gz");
    verify_tarball(&tarball, &manifest.files)?;
    let actual_hash = hash_file(&tarball)?;
    let checksum_path = run_path.join("research-generation.tar.gz.sha256");
    let checksum = fs::read_to_string(&checksum_path)
        .with_context(|| format!("failed to read {}", checksum_path.display()))?;
    let declared_hash = checksum
        .split_whitespace()
        .next()
        .context("archive checksum file is empty")?;
    ensure!(
        declared_hash == actual_hash,
        "archive tarball SHA-256 mismatch"
    );
    Ok(VerifiedArchive {
        generation_id: manifest.generation_id,
        archive_path: run_path.to_path_buf(),
        file_count: manifest.file_count,
        total_bytes: manifest.total_bytes,
        tarball_sha256: actual_hash,
    })
}

fn verify_tarball(tarball: &Path, records: &[FileRecord]) -> anyhow::Result<()> {
    let expected = records
        .iter()
        .map(|record| (format!("files/{}", record.source), record))
        .collect::<BTreeMap<_, _>>();
    let expected_names = expected
        .keys()
        .cloned()
        .chain(["manifest.json".into(), "archive-event.json".into()])
        .collect::<BTreeSet<String>>();
    let decoder = GzDecoder::new(
        File::open(tarball)
            .with_context(|| format!("failed to open archive {}", tarball.display()))?,
    );
    let mut archive = Archive::new(decoder);
    let mut actual_names = BTreeSet::new();
    for entry in archive.entries().context("failed to read tar members")? {
        let mut entry = entry?;
        let path = entry.path()?.to_string_lossy().replace('\\', "/");
        ensure!(
            actual_names.insert(path.clone()),
            "duplicate archive member: {path}"
        );
        if let Some(record) = expected.get(&path) {
            ensure!(
                entry.header().entry_type().is_file(),
                "archive payload is not a regular file: {path}"
            );
            let mut digest = Sha256::new();
            let mut size = 0u64;
            let mut buffer = [0u8; 1024 * 1024];
            loop {
                let read = entry.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
                size += read as u64;
            }
            ensure!(
                size == record.size && format!("{:x}", digest.finalize()) == record.sha256,
                "archive member integrity mismatch: {path}"
            );
        }
    }
    ensure!(
        actual_names == expected_names,
        "archive member set does not match frozen inventory"
    );
    Ok(())
}
