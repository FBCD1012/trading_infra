use std::{collections::BTreeSet, io::Write, path::PathBuf, time::Duration};

use anyhow::{Context, ensure};
use chrono::Utc;
use clap::Parser;
use trading_infra::{
    binance_options_rest::BinanceOptionsRestClient, process_lock::RecoverablePidLock,
};
use trading_research::btc_options::{
    collector::BtcOptionsCollectorV1,
    display::render_options_portrait,
    persistence::{BtcOptionsRecorder, BtcOptionsRecorderConfig},
};

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(about = "Collect and describe public BTC options markets (research only)")]
struct Args {
    #[arg(
        long,
        default_value = "/Users/dongqing/trading_system/logs/btc_options_research_v1"
    )]
    output_dir: PathBuf,
    #[arg(long, default_value_t = 5)]
    interval_sec: u64,
    #[arg(long, default_value_t = 15)]
    catalogue_refresh_min: u64,
    #[arg(long, default_value_t = 60)]
    open_interest_refresh_sec: u64,
    #[arg(long, default_value_t = 60)]
    portrait_interval_sec: u64,
    #[arg(long, default_value_t = 15)]
    minimum_free_gib: u64,
    #[arg(long)]
    proxy: Option<String>,
    #[arg(long)]
    once: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    ensure!(args.interval_sec > 0, "interval-sec must be positive");
    ensure!(
        args.portrait_interval_sec > 0,
        "portrait-interval-sec must be positive"
    );
    std::fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("btc_options_research_runtime.v1.lock"),
        "BTC options research collector",
    )?;
    let proxy = args.proxy.or_else(|| std::env::var("HTTPS_PROXY").ok());
    let client = BinanceOptionsRestClient::new(proxy.as_deref())?;
    let mut collector = BtcOptionsCollectorV1::new((args.interval_sec.max(5) * 3 * 1_000) as i64);
    let mut recorder = BtcOptionsRecorder::open(BtcOptionsRecorderConfig {
        root: args.output_dir.clone(),
        run_id: "btc-options-public-v1".into(),
        config_hash: format!(
            "rest-v1-i{}-oi{}",
            args.interval_sec, args.open_interest_refresh_sec
        ),
        minimum_free_bytes: args.minimum_free_gib.saturating_mul(GIB),
        available_bytes_override: None,
    })?;

    println!("[启动] BTC Options 行情研究 V1 · RESEARCH ONLY · NO TRADE");
    println!("[范围] BTC公开期权 · 合约/IV/Greeks/OI/成交量 · 不启动其他管道");
    let mut last_catalogue_ms = i64::MIN;
    let mut last_oi_ms = i64::MIN;
    let mut last_portrait_ms = i64::MIN;
    loop {
        let now_ms = Utc::now().timestamp_millis();
        if now_ms.saturating_sub(last_catalogue_ms) >= args.catalogue_refresh_min as i64 * 60_000 {
            let catalogue = client
                .fetch_exchange_info()
                .await
                .context("BTC option catalogue unavailable")?;
            collector.replace_catalogue(catalogue)?;
            recorder.replace_catalogue(
                collector.catalogue_time_ms().unwrap_or(now_ms),
                &collector.contracts(),
            )?;
            last_catalogue_ms = now_ms;
        }

        let marks = client
            .fetch_marks()
            .await
            .context("BTC option marks unavailable")?;
        let tickers = client
            .fetch_tickers()
            .await
            .context("BTC option tickers unavailable")?;
        collector.merge_marks(marks)?;
        collector.merge_tickers(tickers)?;

        if now_ms.saturating_sub(last_oi_ms) >= args.open_interest_refresh_sec as i64 * 1_000 {
            for expiry in expiry_codes(&collector.contracts()) {
                match client.fetch_open_interest(&expiry).await {
                    Ok(rows) => collector.merge_open_interest(rows)?,
                    Err(error) => eprintln!("\n[降级] 到期日 {expiry} OI 暂不可用 · {error:#}"),
                }
            }
            last_oi_ms = now_ms;
        }

        let quotes = collector.quotes();
        let raw_written = recorder.append_quotes(&quotes)?;
        let portrait = collector.portrait(Utc::now().timestamp_millis())?;
        let portrait_due =
            now_ms.saturating_sub(last_portrait_ms) >= args.portrait_interval_sec as i64 * 1_000;
        let portrait_written = if portrait_due {
            let written = recorder.append_portrait(&portrait)?;
            if written {
                last_portrait_ms = now_ms;
            }
            written
        } else {
            true
        };
        print!(
            "\r\x1b[2K{} · 写入={}{}",
            render_options_portrait(&portrait).replace('\n', " | "),
            if raw_written && portrait_written {
                "正常"
            } else {
                "暂停(低磁盘)"
            },
            if args.once { "\n" } else { "" },
        );
        std::io::stdout().flush()?;
        if args.once {
            break;
        }
        tokio::time::sleep(Duration::from_secs(args.interval_sec)).await;
    }
    Ok(())
}

fn expiry_codes(
    contracts: &[trading_research::btc_options::BtcOptionContractV1],
) -> BTreeSet<String> {
    contracts
        .iter()
        .filter_map(|contract| {
            let value = contract.symbol.split('-').nth(1)?;
            (value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| value.to_string())
        })
        .collect()
}
