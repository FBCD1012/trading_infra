use super::*;

pub(super) fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

pub(super) fn load_settlement_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    trading_infra::storage::managed_csv::load_unique_column(path, "settlement_id")
}
