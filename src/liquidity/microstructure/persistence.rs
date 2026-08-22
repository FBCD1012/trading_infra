use std::path::Path;

use super::DepthDeltaTapeRow;

pub use trading_infra::depth_tape_persistence::{
    append_depth_behavior_window_csv, append_depth_delta_tape_csv,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthDeltaTapeRetention {
    pub max_bytes: u64,
    pub max_archives: usize,
}

pub fn append_depth_delta_tape_csv_with_retention(
    path: &Path,
    rows: &[DepthDeltaTapeRow],
    retention: DepthDeltaTapeRetention,
) -> anyhow::Result<()> {
    crate::storage::rotate_compressed_if_needed(
        path,
        crate::storage::StorageRetention {
            max_file_bytes: retention.max_bytes,
            max_archives: retention.max_archives,
        },
    )?;
    append_depth_delta_tape_csv(path, rows)
}
