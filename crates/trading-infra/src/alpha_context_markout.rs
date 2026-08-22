use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::Context;
use trading_core::event_contract::SETTLEMENT_PRICE_PROTOCOL;

const FORMAL_SCHEMA: &str = "alpha_context_markout.v4";
const SETTLEMENT_PRICE_SOURCE: &str = "AggTradeLast";

#[derive(Debug, Clone, PartialEq)]
pub struct AlphaContextMarkoutRecord {
    pub sample_time: String,
    pub markout_lag_ms: Option<i64>,
    pub horizon_sec: u64,
    pub alpha_rule_id: String,
    pub alpha_label: String,
    pub alpha_stage: String,
    pub alpha_direction: String,
    pub alpha_selected: bool,
    pub alpha_execution_allowed: bool,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub vp_10m_position: String,
    pub research_action: String,
    pub pre_strategy_state: String,
    pub pre_strategy_reason: String,
    pub event_result_r: f64,
    pub win: bool,
}

pub fn load_alpha_context_markouts_csv(
    path: impl AsRef<Path>,
) -> anyhow::Result<Vec<AlphaContextMarkoutRecord>> {
    let path = path.as_ref();
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(Vec::new());
    };
    let columns = split_csv_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, column)| (column.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for required in [
        "schema_version",
        "settlement_price_source",
        "settlement_price_protocol",
        "timely",
        "sample_time",
        "horizon_sec",
        "alpha_rule_id",
        "alpha_label",
        "alpha_stage",
        "alpha_direction",
        "alpha_selected",
        "alpha_execution_allowed",
        "flow_state",
        "cvd_trend",
        "depth_pressure",
        "vp_10m_position",
        "research_action",
        "pre_strategy_state",
        "pre_strategy_reason",
        "event_result_r",
        "win",
    ] {
        if !indexes.contains_key(required) {
            anyhow::bail!("missing required column `{required}` in {}", path.display());
        }
    }

    let mut records = Vec::new();
    for (line_index, line) in lines.enumerate() {
        let line = line.with_context(|| format!("failed to read line {}", line_index + 2))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv_line(&line);
        let get = |name: &str| -> anyhow::Result<&str> {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
                .ok_or_else(|| anyhow::anyhow!("missing `{name}` at line {}", line_index + 2))
        };
        if get("schema_version")? != FORMAL_SCHEMA
            || get("settlement_price_source")? != SETTLEMENT_PRICE_SOURCE
            || get("settlement_price_protocol")? != SETTLEMENT_PRICE_PROTOCOL
            || !parse_bool(get("timely")?)
        {
            continue;
        }
        let event_result_r = get("event_result_r")?;
        let win = get("win")?;
        if event_result_r.trim().is_empty() || win.trim().is_empty() {
            continue;
        }
        records.push(AlphaContextMarkoutRecord {
            sample_time: get("sample_time")?.to_string(),
            markout_lag_ms: indexes
                .get("markout_lag_ms")
                .and_then(|index| fields.get(*index))
                .filter(|value| !value.trim().is_empty())
                .and_then(|value| value.parse().ok()),
            horizon_sec: get("horizon_sec")?.parse()?,
            alpha_rule_id: get("alpha_rule_id")?.to_string(),
            alpha_label: get("alpha_label")?.to_string(),
            alpha_stage: get("alpha_stage")?.to_string(),
            alpha_direction: get("alpha_direction")?.to_string(),
            alpha_selected: parse_bool(get("alpha_selected")?),
            alpha_execution_allowed: parse_bool(get("alpha_execution_allowed")?),
            flow_state: get("flow_state")?.to_string(),
            cvd_trend: get("cvd_trend")?.to_string(),
            depth_pressure: get("depth_pressure")?.to_string(),
            vp_10m_position: get("vp_10m_position")?.to_string(),
            research_action: get("research_action")?.to_string(),
            pre_strategy_state: get("pre_strategy_state")?.to_string(),
            pre_strategy_reason: get("pre_strategy_reason")?.to_string(),
            event_result_r: event_result_r.parse()?,
            win: parse_bool(win),
        });
    }
    Ok(records)
}

fn parse_bool(value: &str) -> bool {
    matches!(value, "true" | "TRUE" | "1")
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current);
                current = String::new();
            }
            _ => current.push(ch),
        }
    }
    fields.push(current);
    fields
}
