//! Offline display/research CLI. Public aggregate depth is not a rebuilt L2 book.
use anyhow::{Result, ensure};
use chrono::{NaiveDate, NaiveDateTime};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
};
use trading_core::probability_metrics::{binary_log_loss, optional_binary_auc};
use trading_infra::{
    archive::read_verified_csv_zip,
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::{atomic_json, csv::parse_line},
};
use trading_research::raw_joint_model::{fit_logistic, sha};

const DAY: i64 = 86_400_000;
const PATH_NAMES: [&str; 7] = [
    "position_over_vol",
    "last_return_over_vol",
    "prior_return_over_vol",
    "prefix_efficiency",
    "prefix_range_over_vol",
    "wick_imbalance",
    "prefix_vol_over_vol",
];
const LIQ_NAMES: [&str; 9] = [
    "imbalance_20bps",
    "imbalance_100bps",
    "imbalance_200bps",
    "log_capacity_20bps",
    "log_capacity_100bps",
    "log_capacity_200bps",
    "capacity_change_20bps",
    "capacity_change_100bps",
    "capacity_change_200bps",
];
const INTERACTION_NAMES: [&str; 4] = [
    "position_x_imbalance20",
    "recent_return_x_imbalance20",
    "efficiency_x_capacity_change20",
    "range_x_log_capacity20",
];

fn prior_snapshot(times: &[i64], cutoff: i64) -> Option<usize> {
    let index = times.partition_point(|t| *t <= cutoff).checked_sub(1)?;
    (cutoff - times[index] <= 60_000).then_some(index)
}
fn minute_flow(total: f64, buy: f64, count: usize) -> Result<(f64, f64)> {
    ensure!(
        total.is_finite() && buy.is_finite() && total >= 0.0 && buy >= 0.0 && buy <= total,
        "invalid taker quote amounts"
    );
    ensure!(
        total == 0.0 || count > 0,
        "positive quote volume without trades"
    );
    Ok((buy, total - buy))
}

#[derive(Parser)]
struct Args {
    #[arg(long, default_value = "2026-06-01")]
    start: NaiveDate,
    #[arg(long, default_value = "2026-09-16")]
    end: NaiveDate,
    #[arg(long)]
    cache: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    offline: bool,
    #[arg(long)]
    with_flow: bool,
}
#[derive(Clone, Debug)]
struct Candle {
    time: i64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    quote: f64,
    buy_quote: f64,
    trades: usize,
}
#[derive(Clone, Debug)]
struct Depth {
    time: i64,
    bid: [f64; 3],
    ask: [f64; 3],
}
#[derive(Serialize, Deserialize)]
struct Row {
    event_id: String,
    start: i64,
    phase: i64,
    cutoff: i64,
    entry_price: f64,
    strike_price: f64,
    depth_time: i64,
    depth_age_ms: i64,
    t0_depth_time: i64,
    t0_depth_age_ms: i64,
    candle_close_time: i64,
    split: String,
    path: Vec<f64>,
    liquidity: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    flow: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    flow_evidence: Option<Value>,
    terminal_up: bool,
    reversal: bool,
    mae_bps: f64,
    mfe_bps: f64,
    terminal_return_bps: f64,
}
#[derive(Clone)]
struct Archive {
    kind: &'static str,
    date: NaiveDate,
    path: PathBuf,
    url: String,
}

fn archive(cache: &Path, kind: &'static str, date: NaiveDate) -> Archive {
    let name = if kind == "klines" {
        format!("BTCUSDT-1m-{date}.zip")
    } else {
        format!("BTCUSDT-bookDepth-{date}.zip")
    };
    let suffix = if kind == "klines" {
        "klines/BTCUSDT/1m"
    } else {
        "bookDepth/BTCUSDT"
    };
    Archive {
        kind,
        date,
        path: cache.join(kind).join(&name),
        url: format!("https://data.binance.vision/data/futures/um/daily/{suffix}/{name}"),
    }
}
fn fetch(a: &Archive, offline: bool) -> Result<()> {
    let checksum = PathBuf::from(format!("{}.CHECKSUM", a.path.display()));
    if a.path.exists() && checksum.exists() {
        return Ok(());
    }
    ensure!(!offline, "archive absent in offline cache");
    fs::create_dir_all(a.path.parent().unwrap())?;
    for (url, path) in [
        (format!("{}.CHECKSUM", a.url), checksum),
        (a.url.clone(), a.path.clone()),
    ] {
        if path.exists() {
            continue;
        }
        let part = PathBuf::from(format!("{}.part", path.display()));
        let result = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--connect-timeout",
                "5",
                "--max-time",
                "30",
                "--retry",
                "2",
                "--retry-delay",
                "1",
                "--max-filesize",
                "20000000",
                "--output",
            ])
            .arg(&part)
            .arg(&url)
            .output()?;
        if !result.status.success() {
            let _ = fs::remove_file(&part);
            anyhow::bail!("{}: {}", url, String::from_utf8_lossy(&result.stderr));
        }
        ensure!(!path.exists(), "cache changed during download");
        fs::rename(part, path)?;
    }
    Ok(())
}
fn candles(csv: &str) -> Result<Vec<Candle>> {
    let mut rows = Vec::new();
    for line in csv.lines() {
        let f = parse_line(line);
        if f.first().is_some_and(|x| x == "open_time") {
            continue;
        }
        ensure!(f.len() == 12, "invalid candle columns");
        let time: i64 = f[0].parse()?;
        let c = Candle {
            time,
            open: f[1].parse()?,
            high: f[2].parse()?,
            low: f[3].parse()?,
            close: f[4].parse()?,
            quote: f[7].parse()?,
            buy_quote: f[10].parse()?,
            trades: f[8].parse()?,
        };
        minute_flow(c.quote, c.buy_quote, c.trades)?;
        ensure!(
            time % 60000 == 0 && f[6].parse::<i64>()? == time + 59999,
            "non-minute candle/timestamp unit"
        );
        ensure!(
            [c.open, c.high, c.low, c.close]
                .iter()
                .all(|x| x.is_finite() && *x > 0.0)
                && c.high >= c.open.max(c.close)
                && c.low <= c.open.min(c.close),
            "invalid OHLC"
        );
        rows.push(c);
    }
    ensure!(
        rows.windows(2).all(|p| p[0].time < p[1].time),
        "duplicate/nonordered candles"
    );
    Ok(rows)
}
fn depths(csv: &str) -> Result<Vec<Depth>> {
    let mut grouped: BTreeMap<i64, BTreeMap<i64, f64>> = BTreeMap::new();
    for line in csv.lines().skip(1) {
        let f = parse_line(line);
        ensure!(f.len() == 4, "invalid depth columns");
        let time = NaiveDateTime::parse_from_str(&f[0], "%Y-%m-%d %H:%M:%S")?
            .and_utc()
            .timestamp_millis();
        let percent: f64 = f[1].parse()?;
        let quantity: f64 = f[2].parse()?;
        let notional: f64 = f[3].parse()?;
        ensure!(
            percent.is_finite()
                && quantity.is_finite()
                && notional.is_finite()
                && quantity >= 0.0
                && notional >= 0.0,
            "invalid depth values"
        );
        let band = (percent * 100.0).round() as i64;
        if let Some(old) = grouped.entry(time).or_default().insert(band, notional) {
            ensure!(
                old.to_bits() == notional.to_bits(),
                "conflicting duplicate depth"
            );
        }
    }
    let mut rows = Vec::new();
    for (time, bands) in grouped {
        if ![-200, -100, -20, 20, 100, 200]
            .iter()
            .all(|b| bands.contains_key(b))
        {
            continue;
        }
        let bid = [bands[&-20], bands[&-100], bands[&-200]];
        let ask = [bands[&20], bands[&100], bands[&200]];
        ensure!(
            bid.iter().zip(ask).all(|(b, a)| b + a > 0.0),
            "empty complete snapshot"
        );
        // Cumulative range capacity must not shrink for a wider band.
        ensure!(
            bid.windows(2).all(|p| p[0] <= p[1]) && ask.windows(2).all(|p| p[0] <= p[1]),
            "nonmonotonic depth bands"
        );
        rows.push(Depth { time, bid, ask });
    }
    Ok(rows)
}
fn path_features(p: &[Candle], vol: f64) -> Vec<f64> {
    let first = &p[0];
    let last = p.last().unwrap();
    let returns: Vec<_> = p
        .iter()
        .map(|c| (c.close / c.open - 1.0) * 10000.0)
        .collect();
    let position = (last.close / first.open - 1.0) * 10000.0;
    let high = p.iter().map(|c| c.high).fold(f64::NEG_INFINITY, f64::max);
    let low = p.iter().map(|c| c.low).fold(f64::INFINITY, f64::min);
    let upper: f64 = p.iter().map(|c| c.high - c.open.max(c.close)).sum();
    let lower: f64 = p.iter().map(|c| c.open.min(c.close) - c.low).sum();
    vec![
        position / vol,
        returns[returns.len() - 1] / vol,
        returns[returns.len() - 2] / vol,
        position.abs() / returns.iter().map(|r| r.abs()).sum::<f64>().max(1e-9),
        (high / low - 1.0) * 10000.0 / vol,
        (lower - upper) / (upper + lower).max(1e-9),
        returns.iter().map(|r| r * r).sum::<f64>().sqrt() / vol,
    ]
}
fn liquidity_features(d: &Depth, anchor: &Depth) -> Vec<f64> {
    let total: Vec<_> = d.bid.iter().zip(d.ask).map(|(b, a)| b + a).collect();
    let mut result: Vec<_> = d
        .bid
        .iter()
        .zip(d.ask)
        .zip(&total)
        .map(|((b, a), t)| (b - a) / t)
        .collect();
    result.extend(total.iter().map(|t| t.ln()));
    result.extend(
        total
            .iter()
            .enumerate()
            .map(|(i, t)| (t / (anchor.bid[i] + anchor.ask[i])).ln()),
    );
    result
}
fn design(row: &Row, kind: usize) -> Vec<f64> {
    let mut x = row.path.clone();
    let flow_mode = !row.flow.is_empty();
    if flow_mode && kind > 0 {
        x.extend(&row.flow);
    }
    if kind > usize::from(flow_mode) {
        x.extend(&row.liquidity);
    }
    if kind > 1 + usize::from(flow_mode) {
        x.extend([
            row.path[0] * row.liquidity[0],
            row.path[1] * row.liquidity[0],
            row.path[3] * row.liquidity[6],
            row.path[4] * row.liquidity[3],
        ]);
        if flow_mode {
            x.extend([
                row.flow[6] * row.flow[7],
                row.flow[6] * row.flow[8],
                row.flow[0] * row.path[1],
                row.flow[9] * row.flow[7],
            ]);
        }
    }
    x
}
fn feature_names(kind: usize, flow_mode: bool) -> Vec<String> {
    let mut names: Vec<_> = PATH_NAMES.iter().map(|s| s.to_string()).collect();
    if flow_mode && kind > 0 {
        names.extend(
            [
                "recent_imbalance",
                "prior_imbalance",
                "log_recent_quote",
                "log_recent_count",
                "log_mean_quote",
                "quote_growth",
                "aligned_pressure_growth",
                "aligned_response_change",
                "opposing_capacity_change",
                "pressure_to_capacity",
            ]
            .map(str::to_owned),
        );
    }
    if kind > usize::from(flow_mode) {
        names.extend(LIQ_NAMES.iter().map(|s| s.to_string()));
    }
    if kind > 1 + usize::from(flow_mode) {
        names.extend(INTERACTION_NAMES.iter().map(|s| s.to_string()));
        if flow_mode {
            names.extend(
                [
                    "pressure_x_response",
                    "pressure_x_capacity_change",
                    "imbalance_x_recent_return",
                    "pressure_capacity_x_response",
                ]
                .map(str::to_owned),
            );
        }
    }
    names
}
fn split(day: usize, count: usize) -> &'static str {
    let a = count * 60 / 100;
    let b = count * 80 / 100;
    if day == a || day == b {
        "embargo"
    } else if day < a {
        "train"
    } else if day < b {
        "validation"
    } else {
        "test"
    }
}
fn increment(map: &mut BTreeMap<String, usize>, key: &str) {
    *map.entry(key.to_owned()).or_default() += 1;
}
fn paired_day_interval(samples: &[(i64, f64, f64)]) -> Value {
    let mut groups: BTreeMap<i64, (usize, f64, f64)> = BTreeMap::new();
    for (day, loss, brier) in samples {
        let g = groups.entry(*day).or_default();
        g.0 += 1;
        g.1 += loss;
        g.2 += brier;
    }
    if groups.len() < 5 {
        return json!({"days":groups.len(),"intervals":null,"reason":"fewer than five day clusters"});
    }
    let blocks: Vec<_> = groups.into_values().collect();
    let mut state = 20260918u64;
    let mut loss_draws = Vec::new();
    let mut brier_draws = Vec::new();
    for _ in 0..2000 {
        let mut total = (0usize, 0.0, 0.0);
        for _ in &blocks {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let b = blocks[((state >> 32) as usize) % blocks.len()];
            total.0 += b.0;
            total.1 += b.1;
            total.2 += b.2;
        }
        loss_draws.push(total.1 / total.0 as f64);
        brier_draws.push(total.2 / total.0 as f64);
    }
    loss_draws.sort_by(f64::total_cmp);
    brier_draws.sort_by(f64::total_cmp);
    json!({"days":blocks.len(),"method":"paired UTC-day cluster bootstrap; 2000 draws; fixed LCG seed20260918; exploratory unadjusted intervals","log_loss_delta_95":[loss_draws[49],loss_draws[1949]],"brier_delta_95":[brier_draws[49],brier_draws[1949]]})
}
fn metrics(y: &[f64], p: &[f64]) -> Value {
    if y.is_empty() {
        return json!({"events":0});
    }
    let n = y.len() as f64;
    json!({"events":y.len(),"positive_rate":y.iter().sum::<f64>()/n,"log_loss":y.iter().zip(p).map(|(y,p)| binary_log_loss(*p,*y,1e-9)).sum::<f64>()/n,"brier":y.iter().zip(p).map(|(y,p)| (y-p).powi(2)).sum::<f64>()/n,"auc":optional_binary_auc(&p.iter().copied().zip(y.iter().copied()).collect::<Vec<_>>())})
}

fn run(args: &Args) -> Result<Value> {
    ensure!(args.start <= args.end, "invalid date range");
    ensure!(
        !args.output.exists(),
        "research output already exists; use a new directory"
    );
    let start = args
        .start
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    let end = args
        .end
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis()
        + DAY;
    let day_count = ((end - start) / DAY) as usize;
    ensure!(
        (10..=366).contains(&day_count),
        "research needs 10..366 days"
    );
    let mut archives = Vec::new();
    for day in -1..day_count as i64 {
        let date = args.start + chrono::Duration::days(day);
        archives.push(archive(&args.cache, "klines", date));
        if day >= 0 {
            archives.push(archive(&args.cache, "bookDepth", date));
        }
    }
    let jobs = Arc::new(Mutex::new(archives.clone().into_iter()));
    let mut workers = Vec::new();
    for _ in 0..4 {
        let jobs = jobs.clone();
        let offline = args.offline;
        workers.push(thread::spawn(move || -> Result<Vec<Value>> {
            let mut results=Vec::new();
            loop {
                let Some(a)=jobs.lock().map_err(|_| anyhow::anyhow!("download queue poisoned"))?.next() else { break; };
                let status=match fetch(&a,offline) { Ok(())=>json!({"kind":a.kind,"date":a.date,"path":a.path,"url":a.url,"downloaded":true}),Err(e)=>json!({"kind":a.kind,"date":a.date,"path":a.path,"url":a.url,"downloaded":false,"error":format!("{e:#}")}) };
                results.push(status);
            }
            Ok(results)
        }));
    }
    let mut sources = Vec::new();
    for worker in workers {
        sources.extend(
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("archive worker panicked"))??,
        );
    }
    sources.sort_by_key(|s| {
        (
            s["date"].as_str().unwrap().to_owned(),
            s["kind"].as_str().unwrap().to_owned(),
        )
    });
    fs::create_dir_all(&args.output)?;
    atomic_json::write_pretty_durable_new(&args.output.join("sources.json"), &sources)?;
    let mut all_candles = BTreeMap::new();
    let mut all_depths = BTreeMap::new();
    let mut bad_archives = 0;
    for source in &mut sources {
        if source["downloaded"] != true {
            bad_archives += 1;
            continue;
        }
        let path = PathBuf::from(source["path"].as_str().unwrap());
        let loaded = (|| -> Result<usize> {
            let (csv, hash) = read_verified_csv_zip(&path)?;
            source["sha256"] = json!(hash);
            let day = NaiveDate::parse_from_str(source["date"].as_str().unwrap(), "%Y-%m-%d")?
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis();
            if source["kind"] == "klines" {
                let rows = candles(&csv)?;
                let n = rows.len();
                ensure!(
                    rows.iter().all(|r| r.time >= day
                        && r.time < day + DAY
                        && !all_candles.contains_key(&r.time)),
                    "wrong archive date or candle overlap"
                );
                for row in rows {
                    all_candles.insert(row.time, row);
                }
                Ok(n)
            } else {
                let rows = depths(&csv)?;
                let n = rows.len();
                ensure!(
                    rows.iter().all(|r| r.time >= day
                        && r.time < day + DAY
                        && !all_depths.contains_key(&r.time)),
                    "wrong archive date or depth overlap"
                );
                for row in rows {
                    all_depths.insert(row.time, row);
                }
                Ok(n)
            }
        })();
        match loaded {
            Ok(n) => {
                source["verified"] = json!(true);
                source["rows"] = json!(n);
            }
            Err(error) => {
                source["verified"] = json!(false);
                source["parse_error"] = json!(format!("{error:#}"));
                bad_archives += 1;
            }
        }
    }
    atomic_json::write_pretty_durable(&args.output.join("sources.json"), &sources)?;
    writeln!(
        std::io::stdout(),
        "归档核验：{}个文件，{}个不可用；K线={}，完整深度快照={}",
        sources.len(),
        bad_archives,
        all_candles.len(),
        all_depths.len()
    )?;
    let depth: Vec<_> = all_depths.into_values().collect();
    let times: Vec<_> = depth.iter().map(|d| d.time).collect();
    let mut rejects = BTreeMap::new();
    let mut rows = Vec::new();
    let mut counts = BTreeMap::new();
    let mut accepted_windows = 0;
    for t0 in (start..end).step_by(600000) {
        let span: Option<Vec<_>> = (0..10)
            .map(|i| all_candles.get(&(t0 + i * 60000)).cloned())
            .collect();
        let prior: Option<Vec<_>> = (-10..0)
            .map(|i| all_candles.get(&(t0 + i * 60000)).cloned())
            .collect();
        let (Some(span), Some(prior)) = (span, prior) else {
            increment(&mut rejects, "missing_candle_or_pre_t0_history");
            continue;
        };
        let strike = span[0].open;
        let terminal = span[9].close;
        if terminal == strike {
            increment(&mut rejects, "terminal_tie");
            continue;
        }
        let vol = prior
            .iter()
            .map(|c| ((c.close / c.open).ln() * 10000.0).powi(2))
            .sum::<f64>()
            .sqrt()
            .max(0.01);
        let Some(anchor_index) = prior_snapshot(&times, t0) else {
            increment(&mut rejects, "t0_depth_missing_or_age_over_60s");
            continue;
        };
        let mut window = Vec::new();
        let mut rejection = None;
        for minutes in [2usize, 3] {
            let cutoff = t0 + minutes as i64 * 60000;
            let Some(index) = prior_snapshot(&times, cutoff) else {
                rejection = Some("phase_depth_missing_or_age_over_60s");
                break;
            };
            let p = &span[..minutes];
            let entry = p.last().unwrap().close;
            if entry == strike || terminal == entry {
                rejection = Some("prefix_direction_or_reversal_tie");
                break;
            }
            let direction = if entry > strike { 1.0 } else { -1.0 };
            let recent = &p[p.len() - 1];
            let prior_minute = &p[p.len() - 2];
            let capacity = if direction > 0.0 {
                depth[index].ask[0]
            } else {
                depth[index].bid[0]
            };
            let anchor_capacity = if direction > 0.0 {
                depth[anchor_index].ask[0]
            } else {
                depth[anchor_index].bid[0]
            };
            let net = 2.0 * recent.buy_quote - recent.quote;
            let prior_net = 2.0 * prior_minute.buy_quote - prior_minute.quote;
            let flow = if args.with_flow {
                vec![
                    net / recent.quote.max(1.0),
                    prior_net / prior_minute.quote.max(1.0),
                    recent.quote.ln_1p(),
                    (recent.trades as f64).ln_1p(),
                    (recent.quote / (recent.trades as f64).max(1.0)).ln_1p(),
                    ((recent.quote + 1.0) / (prior_minute.quote + 1.0)).ln(),
                    direction * (net - prior_net) / (recent.quote + prior_minute.quote).max(1.0),
                    direction
                        * ((recent.close / recent.open - 1.0)
                            - (prior_minute.close / prior_minute.open - 1.0))
                        * 10000.0
                        / vol,
                    capacity.ln_1p() - anchor_capacity.ln_1p(),
                    direction * net / (capacity + 1.0),
                ]
            } else {
                vec![]
            };
            let flow_evidence = args.with_flow.then(|| json!({"recent_minute":recent.time,"prior_minute":prior_minute.time,"recent_quote":recent.quote,"recent_buy_quote":recent.buy_quote,"recent_sell_quote":recent.quote-recent.buy_quote,"recent_trades":recent.trades,"prior_quote":prior_minute.quote,"prior_buy_quote":prior_minute.buy_quote,"prior_sell_quote":prior_minute.quote-prior_minute.buy_quote,"prior_trades":prior_minute.trades,"opposing_capacity":capacity,"anchor_opposing_capacity":anchor_capacity}));
            let future = &span[minutes..];
            let signed_extremes: Vec<_> = future
                .iter()
                .flat_map(|c| {
                    [
                        direction * (c.high / entry - 1.0) * 10000.0,
                        direction * (c.low / entry - 1.0) * 10000.0,
                    ]
                })
                .collect();
            window.push(Row {
                event_id: format!("vision:BTCUSDT:{t0}"),
                start: t0,
                phase: minutes as i64 * 60,
                cutoff,
                entry_price: entry,
                strike_price: strike,
                depth_time: depth[index].time,
                depth_age_ms: cutoff - depth[index].time,
                t0_depth_time: depth[anchor_index].time,
                t0_depth_age_ms: t0 - depth[anchor_index].time,
                candle_close_time: cutoff - 1,
                split: split(((t0 - start) / DAY) as usize, day_count).to_owned(),
                path: path_features(p, vol),
                liquidity: liquidity_features(&depth[index], &depth[anchor_index]),
                flow,
                flow_evidence,
                terminal_up: terminal > strike,
                reversal: direction * (terminal / entry - 1.0) < 0.0,
                mae_bps: (-signed_extremes
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min))
                .max(0.0),
                mfe_bps: signed_extremes.iter().copied().fold(0.0, f64::max),
                terminal_return_bps: (terminal / entry - 1.0) * 10000.0,
            });
        }
        if let Some(key) = rejection {
            increment(&mut rejects, key);
            continue;
        }
        accepted_windows += 1;
        increment(&mut counts, &window[0].split);
        rows.extend(window);
    }
    let mut writer = BufWriter::new(File::create(args.output.join("dataset.jsonl"))?);
    for row in &rows {
        serde_json::to_writer(&mut writer, row)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    ensure!(
        accepted_windows >= 300,
        "insufficient accepted windows; sources/dataset preserved for diagnosis"
    );
    let mut evaluations = json!({});
    let mut models = json!({});
    let mut prediction_index: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut predictions = BufWriter::new(File::create(args.output.join("predictions.jsonl"))?);
    let design_names: &[&str] = if args.with_flow {
        &[
            "pure_k",
            "k_flow",
            "k_flow_liquidity",
            "k_flow_liquidity_interaction",
        ]
    } else {
        &["pure_k", "k_liquidity", "k_liquidity_interaction"]
    };
    for phase in [120, 180] {
        for target in ["terminal_up", "reversal"] {
            let label = |r: &Row| {
                f64::from(if target == "terminal_up" {
                    r.terminal_up
                } else {
                    r.reversal
                })
            };
            let train: Vec<_> = rows
                .iter()
                .filter(|r| r.phase == phase && r.split == "train")
                .collect();
            for (kind, name) in design_names.iter().enumerate() {
                let x: Vec<_> = train.iter().map(|r| design(r, kind)).collect();
                let y: Vec<_> = train.iter().map(|r| label(r)).collect();
                let model = fit_logistic(&x, &y, feature_names(kind, args.with_flow), 0.1)?;
                let key = format!("phase{phase}_{target}_{name}");
                models[&key] = serde_json::to_value(&model)?;
                for split_name in ["train", "validation", "test"] {
                    let selected: Vec<_> = rows
                        .iter()
                        .filter(|r| r.phase == phase && r.split == split_name)
                        .collect();
                    let probs: Vec<_> = selected
                        .iter()
                        .map(|r| model.predict(&design(r, kind)))
                        .collect::<Result<_>>()?;
                    let labels: Vec<_> = selected.iter().map(|r| label(r)).collect();
                    evaluations[&key][split_name] = metrics(&labels, &probs);
                    prediction_index.insert(format!("{key}_{split_name}"), probs.clone());
                    for (r, p) in selected.iter().zip(probs) {
                        serde_json::to_writer(
                            &mut predictions,
                            &json!({"event_id":r.event_id,"phase":phase,"model":key,"split":split_name,"p":p,"y":label(r)}),
                        )?;
                        predictions.write_all(b"\n")?;
                    }
                }
            }
        }
    }
    predictions.flush()?;
    predictions.get_ref().sync_all()?;
    atomic_json::write_pretty_durable_new(&args.output.join("models.json"), &models)?;
    let mut comparisons = json!({});
    let mut profiles = json!({});
    for phase in [120, 180] {
        let train: Vec<_> = rows
            .iter()
            .filter(|r| r.phase == phase && r.split == "train")
            .collect();
        let mut aligned: Vec<_> = train
            .iter()
            .map(|r| r.path[0].signum() * r.liquidity[0])
            .collect();
        aligned.sort_by(f64::total_cmp);
        let cuts = [aligned[aligned.len() / 3], aligned[aligned.len() * 2 / 3]];
        for split_name in ["validation", "test"] {
            let selected: Vec<_> = rows
                .iter()
                .filter(|r| r.phase == phase && r.split == split_name)
                .collect();
            let mut groups: BTreeMap<String, Vec<&Row>> = BTreeMap::new();
            for row in &selected {
                let sign = row.path[0].signum();
                let prev = sign * row.path[2];
                let recent = sign * row.path[1];
                let response = if prev <= 0.0 {
                    "prior_not_advancing"
                } else if recent >= prev {
                    "enhanced"
                } else {
                    "decayed"
                };
                let value = sign * row.liquidity[0];
                let band = if value < cuts[0] {
                    "low_aligned_depth"
                } else if value < cuts[1] {
                    "middle_aligned_depth"
                } else {
                    "high_aligned_depth"
                };
                groups
                    .entry(format!("{response}_{band}"))
                    .or_default()
                    .push(row);
            }
            let mut group_stats = json!({});
            for (key, group) in groups {
                let n = group.len() as f64;
                group_stats[&key] = json!({"windows":group.len(),"reversal_rate":group.iter().map(|r| f64::from(r.reversal)).sum::<f64>()/n,"mean_mae_bps":group.iter().map(|r| r.mae_bps).sum::<f64>()/n,"mean_mfe_bps":group.iter().map(|r| r.mfe_bps).sum::<f64>()/n});
            }
            profiles[&format!("phase{phase}_{split_name}")] = json!({"train_aligned_20bps_tertile_cuts":cuts,"groups":group_stats,"interpretation":"descriptive strata, not matched confounder-controlled effects; observed prefix direction, not M2/M3 probability"});
            for target in ["terminal_up", "reversal"] {
                let y: Vec<_> = selected
                    .iter()
                    .map(|r| {
                        f64::from(if target == "terminal_up" {
                            r.terminal_up
                        } else {
                            r.reversal
                        })
                    })
                    .collect();
                let train_rate = train
                    .iter()
                    .map(|r| {
                        f64::from(if target == "terminal_up" {
                            r.terminal_up
                        } else {
                            r.reversal
                        })
                    })
                    .sum::<f64>()
                    / train.len() as f64;
                let pure = &prediction_index[&format!("phase{phase}_{target}_pure_k_{split_name}")];
                let base_key = format!("phase{phase}_{target}_{split_name}");
                comparisons[&base_key]["train_prevalence_baseline"] =
                    metrics(&y, &vec![train_rate; y.len()]);
                for name in design_names.iter().skip(1) {
                    let rich =
                        &prediction_index[&format!("phase{phase}_{target}_{name}_{split_name}")];
                    let delta: Vec<_> = selected
                        .iter()
                        .zip(&y)
                        .zip(rich.iter().zip(pure))
                        .map(|((r, y), (p, q))| {
                            (
                                r.start / DAY,
                                binary_log_loss(*p, *y, 1e-9) - binary_log_loss(*q, *y, 1e-9),
                                (p - y).powi(2) - (q - y).powi(2),
                            )
                        })
                        .collect();
                    let n = delta.len().max(1) as f64;
                    comparisons[&base_key][name] = json!({"events":delta.len(),"log_loss_delta_vs_pure_k":delta.iter().map(|d| d.1).sum::<f64>()/n,"brier_delta_vs_pure_k":delta.iter().map(|d| d.2).sum::<f64>()/n,"uncertainty":paired_day_interval(&delta),"negative_delta_is_better":true});
                    if args.with_flow && *name != "k_flow" {
                        let baseline = &prediction_index
                            [&format!("phase{phase}_{target}_k_flow_{split_name}")];
                        let increment: Vec<_> = selected
                            .iter()
                            .zip(&y)
                            .zip(rich.iter().zip(baseline))
                            .map(|((r, y), (p, q))| {
                                (
                                    r.start / DAY,
                                    binary_log_loss(*p, *y, 1e-9) - binary_log_loss(*q, *y, 1e-9),
                                    (p - y).powi(2) - (q - y).powi(2),
                                )
                            })
                            .collect();
                        comparisons[&base_key][name]["increment_vs_k_flow"] = json!({"log_loss_delta":increment.iter().map(|d|d.1).sum::<f64>()/n,"brier_delta":increment.iter().map(|d|d.2).sum::<f64>()/n,"uncertainty":paired_day_interval(&increment)});
                    }
                }
            }
        }
    }
    let report = json!({"schema_version":"vision_liquidity_path_pilot.v1","research_only":true,"actionable":false,"source_tier":"historical_event_time_reconstruction_not_exact_live","start":args.start,"end":args.end,"days":day_count,"archives":sources.len(),"unavailable_archives":bad_archives,"potential_independent_windows":day_count*144,"accepted_independent_windows":accepted_windows,"phase_rows":rows.len(),"window_splits":counts,"rejections":rejects,"dataset_sha256":sha(&args.output.join("dataset.jsonl"))?,"binary_sha256":sha(&std::env::current_exe()?)?,"evaluations":evaluations,"contract":{"depth_max_age_ms":60000,"closed_candles_only":true,"phases":[120,180],"split":"60/20/20 chronological UTC days; first validation/test day embargoed","l2":0.1,"train_only_normalization":true,"target_terminal_up":"final 600s window candle close > T0 open","target_reversal":"final candle close moves against observed T0-to-phase direction, relative to phase entry","path_feature_names":PATH_NAMES,"liquidity_feature_names":LIQ_NAMES,"interaction_feature_names":INTERACTION_NAMES},"caveats":["Aggregate range snapshots are not tick L2, queue position or cancellation/refresh features.","Public archive timestamps have no receive-time availability proof; offline event-time join is not original online availability.","No sub-minute path/crossing order; excursions use later candle extrema, no fills/fees/margin modeling.","Fixed L2; no test-based tuning or posthoc calibration.","Complete-case selection requires both phases/depth; excluded windows can bias observed results.","Historical temporal holdout is not prospective Future OOS; incremental metrics do not prove alpha or trader intent.","Raw capacity changes combine posting, cancellation, execution, repricing and moving-band effects."]});
    let mut report = report;
    if args.with_flow {
        report["schema_version"] = json!("vision_minute_flow_path_pilot.v1");
        report["exploratory_reused_holdout"] = json!(true);
        report["contract"]["designs"] = json!(design_names);
        report["contract"]["flow_feature_names"] = json!(&feature_names(1, true)[7..]);
        report["caveats"].as_array_mut().unwrap().push(json!("Holdout results were inspected before adding minute-flow features; this is exploratory reuse, not fresh OOS. Taker quote flow is not participant identity or cancellation evidence."));
    }
    atomic_json::write_pretty_durable_new(&args.output.join("report.json"), &report)?;
    atomic_json::write_pretty_durable_new(
        &args.output.join("comparisons.json"),
        &json!({"schema_version":"vision_liquidity_path_comparisons.v1","primary_check":"phase180 reversal held-out LogLoss increment from liquidity versus pure K; all other comparisons exploratory","comparisons":comparisons,"conditional_profiles":profiles,"warning":"Unadjusted day bootstrap cannot rule out multi-day dependence, confounding or selection bias; descriptive strata do not prove mechanism."}),
    )?;
    Ok(report)
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("vision-liquidity-path")?;
    let module = guard.module(ModuleDescriptor::new(
        "vision-liquidity-path",
        ObservabilityLayer::Research,
        "vision_liquidity_path_pilot.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    match run(&args) {
        Ok(report) => {
            module.health(
                HealthState::Healthy,
                "historical mapping and fixed comparisons complete",
            );
            module.stopped();
            writeln!(
                std::io::stdout(),
                "研究完成：{}个独立窗口；报告={}",
                report["accepted_independent_windows"],
                args.output.join("report.json").display()
            )?;
            Ok(())
        }
        Err(error) => {
            module.health(HealthState::Unavailable, format!("{error:#}"));
            module.stopped();
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minute_taker_flow_reconstructs_sell_and_rejects_impossible_amounts() {
        assert_eq!(minute_flow(100.0, 70.0, 10).unwrap(), (70.0, 30.0));
        assert!(minute_flow(100.0, 101.0, 10).is_err());
        assert!(minute_flow(f64::NAN, 0.0, 0).is_err());
        assert_eq!(minute_flow(0.0, 0.0, 0).unwrap(), (0.0, 0.0));
    }
    #[test]
    #[ignore = "local 108-day frozen research dataset audit; run explicitly"]
    fn frozen_mapping_has_no_future_joins_or_split_leakage() {
        use std::collections::BTreeSet;
        use std::io::{BufRead, BufReader};
        use trading_core::raw_joint_probability::LogisticModel;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let output = root.join("artifacts/research_runs/vision_liquidity_path_20260918_02");
        let report: Value = atomic_json::read(&output.join("report.json")).unwrap();
        let data = output.join("dataset.jsonl");
        assert_eq!(
            sha(&data).unwrap(),
            report["dataset_sha256"].as_str().unwrap()
        );
        let rows: Vec<Row> = BufReader::new(File::open(&data).unwrap())
            .lines()
            .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
            .collect();
        let mut identities = BTreeSet::new();
        let mut grouped: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
        let start = NaiveDate::from_ymd_opt(2026, 6, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis();
        for r in &rows {
            assert!(identities.insert((&r.event_id, r.phase)));
            assert_eq!(r.cutoff, r.start + r.phase * 1000);
            assert_eq!(r.candle_close_time, r.cutoff - 1);
            assert!(r.depth_time <= r.cutoff && r.t0_depth_time <= r.start);
            assert!((0..=60000).contains(&r.depth_age_ms));
            assert!((0..=60000).contains(&r.t0_depth_age_ms));
            assert_eq!(r.split, split(((r.start - start) / DAY) as usize, 108));
            assert!(r.path.len() == 7 && r.liquidity.len() == 9);
            assert!(r.path.iter().chain(&r.liquidity).all(|x| x.is_finite()));
            assert!(
                r.mae_bps.is_finite()
                    && r.mae_bps >= 0.0
                    && r.mfe_bps.is_finite()
                    && r.mfe_bps >= 0.0
            );
            grouped.entry(&r.event_id).or_default().push(r);
        }
        assert_eq!(rows.len(), 30240);
        assert_eq!(grouped.len(), 15120);
        let mut previous_end = None;
        for window in grouped.values() {
            assert_eq!(window.len(), 2);
            assert_eq!(window[0].split, window[1].split);
            assert_eq!((window[0].phase, window[1].phase), (120, 180));
            if let Some(end) = previous_end {
                assert!(window[0].start >= end);
            }
            previous_end = Some(window[0].start + 600000);
        }
        let models: Value = atomic_json::read(&output.join("models.json")).unwrap();
        for (key, value) in models.as_object().unwrap() {
            let model: LogisticModel = serde_json::from_value(value.clone()).unwrap();
            let phase = if key.starts_with("phase120") {
                120
            } else {
                180
            };
            let kind = if key.ends_with("interaction") {
                2
            } else if key.ends_with("liquidity") {
                1
            } else {
                0
            };
            let train: Vec<_> = rows
                .iter()
                .filter(|r| r.phase == phase && r.split == "train")
                .collect();
            for j in 0..model.means.len() {
                let mean =
                    train.iter().map(|r| design(r, kind)[j]).sum::<f64>() / train.len() as f64;
                assert!(
                    (mean - model.means[j]).abs() < 1e-10,
                    "train-only mean {key}/{j}"
                );
            }
        }
        let sources: Vec<Value> = atomic_json::read(&output.join("sources.json")).unwrap();
        assert_eq!(sources.len(), 217);
        assert!(
            sources
                .iter()
                .all(|s| s["verified"] == true && s["sha256"].as_str().unwrap().len() == 64)
        );
    }
    #[test]
    fn paired_day_interval_resamples_days_and_is_repeatable() {
        let samples: Vec<_> = (0..8).map(|day| (day, -0.01, -0.005)).collect();
        let result = paired_day_interval(&samples);
        assert_eq!(result["days"], 8);
        assert_eq!(paired_day_interval(&samples), result);
        assert!((result["log_loss_delta_95"][0].as_f64().unwrap() + 0.01).abs() < 1e-12);
        assert!(paired_day_interval(&[(0, 0.0, 0.0)])["intervals"].is_null());
    }
    #[test]
    fn utc_days_are_grouped_and_boundary_days_embargoed() {
        assert_eq!(split(63, 108), "train");
        assert_eq!(split(64, 108), "embargo");
        assert_eq!(split(65, 108), "validation");
        assert_eq!(split(86, 108), "embargo");
        assert_eq!(split(87, 108), "test");
        assert_eq!(split(107, 108), "test");
    }
    #[test]
    fn incomplete_and_conflicting_depth_are_not_fabricated() {
        let header = "timestamp,percentage,depth,notional\n";
        assert!(
            depths(&format!("{header}2026-06-01 00:00:01,-0.20,1,100\n"))
                .unwrap()
                .is_empty()
        );
        assert!(
            depths(&format!(
                "{header}2026-06-01 00:00:01,-0.20,1,100\n2026-06-01 00:00:01,-0.20,2,200\n"
            ))
            .is_err()
        );
    }
    #[test]
    fn malformed_ohlc_and_timestamp_units_rejected() {
        assert!(candles("0,100,90,80,100,1,59999,100,1,0,0,0").is_err());
        assert!(candles("0,100,110,90,100,1,59999000,100,1,0,0,0").is_err());
    }
    #[test]
    fn k_features_ignore_appended_future_candles() {
        let mut p = vec![
            Candle {
                time: 0,
                open: 100.0,
                high: 102.0,
                low: 99.0,
                close: 101.0,
                quote: 100.0,
                buy_quote: 70.0,
                trades: 10,
            },
            Candle {
                time: 60000,
                open: 101.0,
                high: 104.0,
                low: 100.0,
                close: 103.0,
                quote: 100.0,
                buy_quote: 70.0,
                trades: 10,
            },
        ];
        let known = path_features(&p[..2], 10.0);
        p.push(Candle {
            time: 120000,
            open: 103.0,
            high: 1000.0,
            low: 0.01,
            close: 0.02,
            quote: 100.0,
            buy_quote: 70.0,
            trades: 10,
        });
        assert_eq!(path_features(&p[..2], 10.0), known);
        assert_eq!(feature_names(0, false).len(), 7);
        assert_eq!(feature_names(1, false).len(), 16);
        assert_eq!(feature_names(2, false).len(), 20);
        assert_eq!(feature_names(1, true).len(), 17);
        assert_eq!(feature_names(2, true).len(), 26);
        assert_eq!(feature_names(3, true).len(), 34);
    }
    #[test]
    fn join_never_uses_future_and_rejects_old_snapshot() {
        assert_eq!(
            prior_snapshot(&[90_000, 110_000, 130_000], 120_000),
            Some(1)
        );
        assert_eq!(prior_snapshot(&[130_000], 120_000), None);
        assert_eq!(prior_snapshot(&[1_000], 120_000), None);
        assert_eq!(prior_snapshot(&[60_000], 120_000), Some(0));
    }
}
