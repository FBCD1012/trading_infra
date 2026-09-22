//! Verified public historical inputs. No live availability or market-health claims.
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
};

pub fn visit_verified_csv(
    path: &Path,
    max_expanded_bytes: u64,
    max_line_bytes: usize,
    mut consume: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    ensure!(
        max_expanded_bytes > 0 && max_line_bytes > 0 && max_line_bytes <= 1_048_576,
        "invalid stream budgets"
    );
    let checksum = std::fs::read_to_string(format!("{}.CHECKSUM", path.display()))?;
    let expected = checksum
        .split_whitespace()
        .next()
        .context("empty checksum")?;
    let actual = crate::archive::hash_file(path)?;
    ensure!(
        expected.len() == 64 && actual == expected,
        "historical archive checksum mismatch"
    );
    let canonical = path.canonicalize()?;
    let listing = Command::new("unzip").arg("-Z1").arg(&canonical).output()?;
    ensure!(listing.status.success(), "zip listing failed");
    let names = String::from_utf8(listing.stdout)?;
    let entries: Vec<_> = names.lines().collect();
    ensure!(
        entries.len() == 1
            && entries[0].ends_with(".csv")
            && !entries[0].contains(['/', '\\'])
            && !entries[0].starts_with('-'),
        "archive requires one safe CSV member"
    );
    let mut child = Command::new("unzip")
        .arg("-p")
        .arg(&canonical)
        .arg(entries[0])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| -> Result<()> {
        let mut reader = BufReader::new(child.stdout.take().context("missing zip output")?);
        let mut total = 0u64;
        loop {
            let mut bytes = Vec::new();
            let n = reader
                .by_ref()
                .take((max_line_bytes + 1) as u64)
                .read_until(b'\n', &mut bytes)?;
            if n == 0 {
                break;
            }
            ensure!(n <= max_line_bytes, "historical CSV line budget exceeded");
            total = total
                .checked_add(n as u64)
                .context("expanded byte overflow")?;
            ensure!(
                total <= max_expanded_bytes,
                "historical CSV expanded budget exceeded"
            );
            let line = std::str::from_utf8(&bytes)?.trim_end_matches(['\r', '\n']);
            consume(line)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(status.success(), "historical decompression failed");
    ensure!(
        crate::archive::hash_file(path)? == actual,
        "archive changed during stream"
    );
    Ok(())
}

/// Stream strict USD-M archive rows; aggregate count is distinct from underlying IDs.
pub fn visit_agg_trades(
    path: &Path,
    mut consume: impl FnMut(trading_core::historical_market::HistoricalAggTrade) -> Result<()>,
) -> Result<u64> {
    use trading_core::historical_market::HistoricalAggTrade;
    let mut previous: Option<(u64, i64)> = None;
    let mut count = 0;
    visit_verified_csv(path, 1_000_000_000, 4096, |line| {
        if line
            == "agg_trade_id,price,quantity,first_trade_id,last_trade_id,transact_time,is_buyer_maker"
        {
            return Ok(());
        }
        let f = crate::storage::csv::parse_line(line);
        ensure!(f.len() == 7, "invalid aggregate columns");
        let aggressive_buy = match f[6].as_str() {
            "false" => true,
            "true" => false,
            _ => anyhow::bail!("invalid maker flag"),
        };
        let t = HistoricalAggTrade {
            aggregate_id: f[0].parse()?,
            price: f[1].parse()?,
            quantity: f[2].parse()?,
            first_trade_id: f[3].parse()?,
            last_trade_id: f[4].parse()?,
            event_time_ms: f[5].parse()?,
            aggressive_buy,
        };
        t.validate()?;
        ensure!(
            previous.is_none_or(|(id, time)| t.aggregate_id > id && t.event_time_ms >= time),
            "unordered or duplicate historical executions"
        );
        previous = Some((t.aggregate_id, t.event_time_ms));
        count += 1;
        consume(t)
    })?;
    ensure!(count > 0, "empty aggregate archive");
    Ok(count)
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum ArchiveKind {
    AggTrades,
    Kline1m,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ArchiveSource {
    pub schema_version: String,
    pub symbol: String,
    pub day: chrono::NaiveDate,
    pub kind: ArchiveKind,
    pub url: String,
    pub path: std::path::PathBuf,
    pub sha256: String,
    pub compressed_bytes: u64,
}

/// Sequential, locked cache manager. Official static downloads never use live REST.
pub fn cached_daily_archive(
    root: &Path,
    symbol: &str,
    day: chrono::NaiveDate,
    kind: ArchiveKind,
    allow_download: bool,
) -> Result<ArchiveSource> {
    ensure!(
        !symbol.is_empty()
            && symbol.len() <= 30
            && symbol
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
        "invalid archive symbol"
    );
    let (folder, name, url_folder) = match kind {
        ArchiveKind::AggTrades => (
            "aggTrades",
            format!("{symbol}-aggTrades-{day}.zip"),
            format!("aggTrades/{symbol}"),
        ),
        ArchiveKind::Kline1m => (
            "klines",
            format!("{symbol}-1m-{day}.zip"),
            format!("klines/{symbol}/1m"),
        ),
    };
    let directory = root.join(folder);
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(&name);
    let checksum_path = directory.join(format!("{name}.CHECKSUM"));
    let _lock = crate::process_lock::AdvisoryFileLock::acquire(
        &directory.join(format!(".{name}.lock")),
        "historical cache busy",
    )?;
    let url = format!("https://data.binance.vision/data/futures/um/daily/{url_folder}/{name}");
    if !path.exists() || !checksum_path.exists() {
        ensure!(allow_download, "archive absent in offline cache: {name}");
        let _download_lock = crate::process_lock::AdvisoryFileLock::acquire(
            &root.join(".historical-download.lock"),
            "historical download budget busy",
        )?;
        // Do not overwrite partial or unverified user cache. Recovery is explicit.
        ensure!(
            !path.exists() && !checksum_path.exists(),
            "partial cache needs explicit recovery: {name}"
        );
        let temp = directory.join(format!(".{name}.{}.part", std::process::id()));
        let checksum_temp = directory.join(format!(".{name}.{}.checksum.part", std::process::id()));
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(60))
            .build()?;
        let download = |url: &str, target: &Path, budget: u64| -> Result<()> {
            let mut last = None;
            for _ in 0..2 {
                let attempt = (|| -> Result<()> {
                    let response = client.get(url).send()?.error_for_status()?;
                    ensure!(
                        response.content_length().is_none_or(|n| n <= budget),
                        "archive download budget exceeded"
                    );
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(target)?;
                    let n = std::io::copy(&mut response.take(budget + 1), &mut file)?;
                    ensure!(n <= budget, "archive download budget exceeded");
                    file.sync_all()?;
                    Ok(())
                })();
                match attempt {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        last = Some(e);
                        if target.exists() {
                            std::fs::remove_file(target)?;
                        }
                    }
                }
            }
            Err(last.context("download failed")?)
        };
        let result = (|| -> Result<()> {
            download(&format!("{url}.CHECKSUM"), &checksum_temp, 4096)?;
            download(&url, &temp, 256_000_000)?;
            let expected = std::fs::read_to_string(&checksum_temp)?
                .split_whitespace()
                .next()
                .context("empty checksum")?
                .to_owned();
            ensure!(
                crate::archive::hash_file(&temp)? == expected,
                "download checksum mismatch"
            );
            std::fs::rename(&temp, &path)?;
            std::fs::rename(&checksum_temp, &checksum_path)?;
            std::fs::File::open(&directory)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            for p in [&temp, &checksum_temp] {
                if p.exists() {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        result?;
    }
    let sha256 = crate::archive::hash_file(&path)?;
    let expected = std::fs::read_to_string(&checksum_path)?
        .split_whitespace()
        .next()
        .context("empty checksum")?
        .to_owned();
    ensure!(sha256 == expected, "cached archive checksum mismatch");
    Ok(ArchiveSource {
        schema_version: "historical_archive_source.v1".into(),
        symbol: symbol.into(),
        day,
        kind,
        url,
        path: path.clone(),
        sha256,
        compressed_bytes: std::fs::metadata(path)?.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_cache_never_downloads_or_accepts_unsafe_symbols() {
        let root = std::env::temp_dir().join(format!("historical-cache-{}", std::process::id()));
        let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 16).unwrap();
        assert!(cached_daily_archive(&root, "../BTC", day, ArchiveKind::AggTrades, false).is_err());
        assert!(!root.exists());
        assert!(
            cached_daily_archive(&root, "BTCUSDT", day, ArchiveKind::AggTrades, false).is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn verified_reader_streams_and_enforces_budgets() {
        let root = std::env::temp_dir().join(format!("historical-reader-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("sample.csv"), "header\n1,2\n").unwrap();
        assert!(
            std::process::Command::new("zip")
                .current_dir(&root)
                .args(["-q", "sample.zip", "sample.csv"])
                .status()
                .unwrap()
                .success()
        );
        let path = root.join("sample.zip");
        let sha = crate::archive::hash_file(&path).unwrap();
        std::fs::write(
            root.join("sample.zip.CHECKSUM"),
            format!("{sha}  sample.zip\n"),
        )
        .unwrap();
        let mut lines = Vec::new();
        visit_verified_csv(&path, 100, 20, |l| {
            lines.push(l.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(lines, ["header", "1,2"]);
        assert!(visit_verified_csv(&path, 5, 20, |_| Ok(())).is_err());
        assert!(visit_verified_csv(&path, 100, 3, |_| Ok(())).is_err());
        assert!(
            visit_verified_csv(&path, 100, 20, |_| anyhow::bail!("consumer rejected")).is_err()
        );
        std::fs::write(
            root.join("sample.zip.CHECKSUM"),
            format!("{}  sample.zip\n", "0".repeat(64)),
        )
        .unwrap();
        assert!(visit_verified_csv(&path, 100, 20, |_| Ok(())).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
