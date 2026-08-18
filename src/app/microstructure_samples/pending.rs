use super::*;

pub(super) fn pending_markouts_path(markout_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.pending.json", markout_path.display()))
}

pub(super) fn load_pending_markouts(
    path: &Path,
) -> anyhow::Result<VecDeque<PendingMicrostructureMarkout>> {
    if !path.exists() {
        return Ok(VecDeque::new());
    }
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub(super) fn persist_pending_markouts(
    path: &Path,
    pending: &VecDeque<PendingMicrostructureMarkout>,
) -> anyhow::Result<()> {
    if pending.is_empty() {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        return Ok(());
    }
    trading_infra::storage::atomic_json::write_compact(path, pending)
}
