use super::*;

pub(super) fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

pub(super) fn load_settlement_ids(path: &Path) -> anyhow::Result<HashSet<String>> {
    let Ok(file) = File::open(path) else {
        return Ok(HashSet::new());
    };
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(HashSet::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let Some(id_index) = headers.iter().position(|field| field == "settlement_id") else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if let Some(id) = fields.get(id_index).filter(|id| !id.is_empty()) {
            ids.insert(id.clone());
        }
    }
    Ok(ids)
}
