use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::Context;

use trading_core::event_contract::{EventContractPayoff, SETTLEMENT_PRICE_PROTOCOL};
use trading_infra::storage::csv::parse_line;

const SCHEMA: &str = "cross_market_probability.v2";
const SETTLEMENT_PRICE_SOURCE: &str = "AggTradeLast";

#[derive(Debug, Clone, PartialEq)]
pub struct CrossMarketStateSummary {
    pub state: String,
    pub action: String,
    pub settled_samples: usize,
    pub timely_samples: usize,
    pub trade_samples: usize,
    pub wins: usize,
    pub win_rate: Option<f64>,
    pub expectancy_r: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrossMarketProbabilityReport {
    pub settled_rows: usize,
    pub timely_rows: usize,
    pub actionable_rows: usize,
    pub groups: Vec<CrossMarketStateSummary>,
}

#[derive(Debug)]
struct SettledRow {
    state: String,
    action: String,
    timely: bool,
    guidance_win: bool,
}

pub fn build_report(path: &Path) -> anyhow::Result<CrossMarketProbabilityReport> {
    let rows = load_rows(path)?;
    let mut grouped = BTreeMap::<(String, String), Vec<&SettledRow>>::new();
    for row in &rows {
        grouped
            .entry((row.state.clone(), row.action.clone()))
            .or_default()
            .push(row);
    }
    let groups = grouped
        .into_iter()
        .map(|((state, action), rows)| {
            let timely_samples = rows.iter().filter(|row| row.timely).count();
            let trade_samples = if matches!(action.as_str(), "Long" | "Short") {
                timely_samples
            } else {
                0
            };
            let wins = if trade_samples > 0 {
                rows.iter()
                    .filter(|row| row.timely && row.guidance_win)
                    .count()
            } else {
                0
            };
            let win_rate = (trade_samples > 0).then(|| wins as f64 / trade_samples as f64);
            let expectancy_r =
                win_rate.map(|rate| EventContractPayoff::standard().expectancy_r(rate));
            CrossMarketStateSummary {
                state,
                action,
                settled_samples: rows.len(),
                timely_samples,
                trade_samples,
                wins,
                win_rate,
                expectancy_r,
            }
        })
        .collect::<Vec<_>>();
    Ok(CrossMarketProbabilityReport {
        settled_rows: rows.len(),
        timely_rows: rows.iter().filter(|row| row.timely).count(),
        actionable_rows: groups.iter().map(|group| group.trade_samples).sum(),
        groups,
    })
}

pub fn format_report(report: &CrossMarketProbabilityReport) -> String {
    let timely_rate = if report.settled_rows == 0 {
        0.0
    } else {
        report.timely_rows as f64 / report.settled_rows as f64
    };
    let mut lines = vec![format!(
        "XPA-10M 跨市场概率研究 | 已结算={} | 及时={} ({:.1}%) | 可执行指导={}",
        report.settled_rows,
        report.timely_rows,
        timely_rate * 100.0,
        report.actionable_rows
    )];
    for group in &report.groups {
        let metrics = match (group.win_rate, group.expectancy_r) {
            (Some(win_rate), Some(expectancy_r)) => format!(
                "交易样本={} | 胜率={:.1}% | EV={:+.3}R",
                group.trade_samples,
                win_rate * 100.0,
                expectancy_r
            ),
            _ => "观察状态，不计交易EV".to_string(),
        };
        lines.push(format!(
            "{} / {} | 结算={} | 及时={} | {}",
            group.state, group.action, group.settled_samples, group.timely_samples, metrics
        ));
    }
    lines.join("\n")
}

fn load_rows(path: &Path) -> anyhow::Result<Vec<SettledRow>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.context("XPA CSV is empty")?;
    let columns = parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut rows = Vec::new();
    for line in lines {
        let fields = parse_line(&line?);
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some(SCHEMA) {
            continue;
        }
        if get("settlement_price_source") != Some(SETTLEMENT_PRICE_SOURCE)
            || get("settlement_price_protocol") != Some(SETTLEMENT_PRICE_PROTOCOL)
        {
            continue;
        }
        let Some(state) = get("state") else {
            continue;
        };
        let Some(action) = get("action") else {
            continue;
        };
        let Some(timely) = get("timely").and_then(|value| value.parse().ok()) else {
            continue;
        };
        let Some(guidance_win) = get("guidance_win").and_then(|value| value.parse().ok()) else {
            continue;
        };
        rows.push(SettledRow {
            state: state.to_string(),
            action: action.to_string(),
            timely,
            guidance_win,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{build_report, format_report};

    #[test]
    fn report_excludes_no_trade_states_from_ev() {
        let path = std::env::temp_dir().join(format!(
            "xpa-report-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "schema_version,settlement_price_source,settlement_price_protocol,state,action,timely,guidance_win\n\
             cross_market_probability.v2,AggTradeLast,first-post-boundary-agg-trade.v1,ConsensusFollow,Long,true,true\n\
             cross_market_probability.v2,AggTradeLast,first-post-boundary-agg-trade.v1,ConsensusFollow,Long,true,false\n\
             cross_market_probability.v2,AggTradeLast,first-post-boundary-agg-trade.v1,DivergenceWatch,NoTrade,true,true\n\
             cross_market_probability.v2,AggTradeLast,first-post-boundary-agg-trade.v1,ConsensusFollow,Long,false,true\n\
             cross_market_probability.v1,,,ConsensusFollow,Long,true,true\n",
        )
        .expect("write fixture");

        let report = build_report(&path).expect("build report");
        let _ = fs::remove_file(path);

        assert_eq!(report.settled_rows, 4);
        assert_eq!(report.timely_rows, 3);
        assert_eq!(report.actionable_rows, 2);
        let trade = report
            .groups
            .iter()
            .find(|group| group.action == "Long")
            .expect("long group");
        assert_eq!(trade.trade_samples, 2);
        assert_eq!(trade.win_rate, Some(0.5));
        assert!(
            trade
                .expectancy_r
                .is_some_and(|value| (value + 0.1).abs() < 1e-12)
        );
        let watch = report
            .groups
            .iter()
            .find(|group| group.action == "NoTrade")
            .expect("watch group");
        assert_eq!(watch.win_rate, None);
        assert!(format_report(&report).contains("观察状态，不计交易EV"));
    }

    #[test]
    fn missing_signal_file_is_an_empty_report() {
        let path = std::env::temp_dir().join(format!(
            "missing-xpa-report-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let _ = fs::remove_file(&path);

        let report = build_report(&path).expect("empty report");

        assert_eq!(report.settled_rows, 0);
        assert_eq!(report.actionable_rows, 0);
    }
}
