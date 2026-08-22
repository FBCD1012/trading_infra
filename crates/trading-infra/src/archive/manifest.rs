use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileRecord {
    pub source: String,
    pub size: u64,
    pub mtime_ns: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveManifest {
    pub schema_version: u32,
    pub generation_id: String,
    pub created_at: String,
    pub files: Vec<FileRecord>,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveEvent {
    pub schema_version: u32,
    pub generation_id: String,
    pub archived_at: String,
    pub status: String,
    pub config_path: String,
    pub config_sha256: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArchive {
    pub generation_id: String,
    pub archive_path: std::path::PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
    pub tarball_sha256: String,
}
