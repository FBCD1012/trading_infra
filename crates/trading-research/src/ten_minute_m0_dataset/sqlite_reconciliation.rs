use super::*;

use super::admission::same_contract_price;

pub struct M0SqliteSnapshotReader {
    connection: Connection,
    cutoff_ms: i64,
    high_water: M0SqliteHighWaterV1,
    config: M0CoreAdmissionConfigV1,
    finished: bool,
}

impl M0SqliteSnapshotReader {
    pub fn open(
        path: &Path,
        cutoff_ms: i64,
        config: M0CoreAdmissionConfigV1,
    ) -> anyhow::Result<Self> {
        ensure!(cutoff_ms >= 0, "M0 SQLite cutoff must be non-negative");
        config.validate()?;
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("failed to open M0 settlement SQLite {}", path.display()))?;
        connection.busy_timeout(Duration::from_secs(30))?;
        validate_sqlite_schema(&connection)?;
        connection.execute_batch("BEGIN DEFERRED TRANSACTION")?;
        let high_water = M0SqliteHighWaterV1 {
            task_rowid: high_water_before(&connection, "settlement_tasks", cutoff_ms)?,
            evidence_rowid: high_water(&connection, "settlement_evidence")?,
            result_rowid: high_water_before(&connection, "settlement_results", cutoff_ms)?,
        };
        Ok(Self {
            connection,
            cutoff_ms,
            high_water,
            config,
            finished: false,
        })
    }

    pub fn load(&mut self) -> anyhow::Result<M0CoreSqliteSnapshotV1> {
        ensure!(
            !self.finished,
            "M0 SQLite snapshot reader is already closed"
        );
        let result = self.load_inner();
        self.finished = true;
        let rollback = self.connection.execute_batch("ROLLBACK");
        match (result, rollback) {
            (Ok(snapshot), Ok(())) => Ok(snapshot),
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error).context("failed to close M0 SQLite snapshot"),
        }
    }

    fn load_inner(&self) -> anyhow::Result<M0CoreSqliteSnapshotV1> {
        let mut statement = self.connection.prepare(
            "SELECT
                t.settlement_id, t.state, t.adapter_version, t.payload_version,
                t.target_ts_ms, t.price_protocol, t.payload_json,
                e.source, e.target_ts_ms, e.actual_ts_ms, e.price, e.lag_ms, e.timely,
                r.result_version
             FROM settlement_tasks t
             LEFT JOIN settlement_evidence e
               ON e.settlement_id = t.settlement_id AND e.rowid <= ?2
             LEFT JOIN settlement_results r
               ON r.settlement_id = t.settlement_id
              AND r.rowid <= ?3 AND r.created_at_ms <= ?4
             WHERE t.rowid <= ?1
               AND t.created_at_ms <= ?4
               AND t.settlement_id GLOB 'ten_minute_pricing:*'",
        )?;
        let rows = statement.query_map(
            params![
                self.high_water.task_rowid,
                self.high_water.evidence_rowid,
                self.high_water.result_rowid,
                self.cutoff_ms
            ],
            |row| {
                Ok(SqliteM0JoinedRow {
                    settlement_id: row.get(0)?,
                    state: row.get(1)?,
                    adapter_version: row.get(2)?,
                    payload_version: row.get(3)?,
                    target_ts_ms: row.get(4)?,
                    price_protocol: row.get(5)?,
                    payload_json: row.get(6)?,
                    evidence: row
                        .get::<_, Option<String>>(7)?
                        .map(|source| -> rusqlite::Result<M0CoreEvidenceV1> {
                            Ok(M0CoreEvidenceV1 {
                                source,
                                target_ts_ms: required_joined(row.get(8)?)?,
                                actual_ts_ms: required_joined(row.get(9)?)?,
                                price: required_joined(row.get(10)?)?,
                                lag_ms: required_joined(row.get(11)?)?,
                                timely: required_joined::<i64>(row.get(12)?)? != 0,
                            })
                        })
                        .transpose()?,
                    result: row
                        .get::<_, Option<String>>(13)?
                        .map(|result_version| M0CoreResultIdentityV1 { result_version }),
                })
            },
        )?;

        let mut admitted = Vec::new();
        let mut rejected = Vec::new();
        for row in rows {
            let row = row?;
            let task = match row.decode_task() {
                Ok(task) => task,
                Err(error) => {
                    rejected.push(M0RejectedRowV1 {
                        settlement_id: row.settlement_id,
                        event_cluster_id: None,
                        reason: M0RejectionReasonV1::ContextMismatch,
                        detail: format!("invalid ten-minute payload: {error:#}"),
                    });
                    continue;
                }
            };
            match admit_m0_core_row(task, row.evidence, row.result, &self.config) {
                Ok(core) => admitted.push(core),
                Err(rejection) => rejected.push(rejection),
            }
        }
        admitted.sort_by(|left, right| {
            left.target_ms
                .cmp(&right.target_ms)
                .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
                .then_with(|| left.sample_time_ms.cmp(&right.sample_time_ms))
                .then_with(|| left.sample_id.cmp(&right.sample_id))
        });
        let mut seen_events = BTreeSet::new();
        admitted.retain(|row| {
            if seen_events.insert(row.event_cluster_id.clone()) {
                true
            } else {
                rejected.push(M0RejectedRowV1 {
                    settlement_id: row.settlement_id.clone(),
                    event_cluster_id: Some(row.event_cluster_id.clone()),
                    reason: M0RejectionReasonV1::DuplicateEvent,
                    detail: "duplicate eligible M0 event".to_string(),
                });
                false
            }
        });
        rejected.sort_by(|left, right| {
            left.settlement_id
                .cmp(&right.settlement_id)
                .then_with(|| left.reason.cmp(&right.reason))
        });

        Ok(M0CoreSqliteSnapshotV1 {
            cutoff_ms: self.cutoff_ms,
            high_water: self.high_water,
            accepted: admitted,
            rejected,
        })
    }
}

impl Drop for M0SqliteSnapshotReader {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.connection.execute_batch("ROLLBACK");
        }
    }
}

pub fn load_core_sqlite_snapshot(
    path: &Path,
    cutoff_ms: i64,
    config: &M0CoreAdmissionConfigV1,
) -> anyhow::Result<M0CoreSqliteSnapshotV1> {
    M0SqliteSnapshotReader::open(path, cutoff_ms, config.clone())?.load()
}

pub fn reconcile_m0_core_with_markouts(
    core: &[M0CoreRowV1],
    markouts_path: &Path,
    csv_source_cutoff_ms: i64,
    config: &M0CoreAdmissionConfigV1,
) -> anyhow::Result<M0ReconciliationV1> {
    ensure!(
        csv_source_cutoff_ms >= 0,
        "M0 CSV source cutoff must be non-negative"
    );
    config.validate()?;
    let csv_rows = load_reconciliation_markouts(markouts_path, csv_source_cutoff_ms, config)?;
    let mut core_by_id = BTreeMap::new();
    for row in core {
        ensure!(
            core_by_id.insert(row.settlement_id.clone(), row).is_none(),
            "duplicate M0 core settlement id {}",
            row.settlement_id
        );
    }

    let mut report = M0ReconciliationV1::default();
    for (settlement_id, row) in &core_by_id {
        let Some(csv) = csv_rows.get(settlement_id) else {
            if row.evidence_ts_ms > csv_source_cutoff_ms {
                report.pending += 1;
            } else {
                report.sqlite_only += 1;
                report.conflicts.push(M0ReconciliationConflictV1 {
                    settlement_id: settlement_id.clone(),
                    fields: vec!["missing_csv".to_string()],
                });
            }
            continue;
        };
        let fields = reconciliation_differences(row, csv);
        if fields.is_empty() {
            report.matched += 1;
        } else {
            report.conflicts.push(M0ReconciliationConflictV1 {
                settlement_id: settlement_id.clone(),
                fields,
            });
        }
    }
    for settlement_id in csv_rows.keys() {
        if !core_by_id.contains_key(settlement_id) {
            report.csv_only += 1;
            report.conflicts.push(M0ReconciliationConflictV1 {
                settlement_id: settlement_id.clone(),
                fields: vec!["missing_sqlite".to_string()],
            });
        }
    }
    report
        .conflicts
        .sort_by(|left, right| left.settlement_id.cmp(&right.settlement_id));
    Ok(report)
}

#[derive(Debug, Clone)]
struct ReconciliationMarkoutV1 {
    settlement_id: String,
    sample_id: String,
    event_cluster_id: String,
    sample_time_ms: i64,
    target_ms: i64,
    evidence_ts_ms: i64,
    source: String,
    lag_ms: i64,
    strike_price: f64,
    settlement_price: f64,
    actual_up: f64,
    flat: bool,
    raw_structural_up_probability: f64,
    feature_version: String,
    protocol_hash: String,
}

fn load_reconciliation_markouts(
    path: &Path,
    cutoff_ms: i64,
    config: &M0CoreAdmissionConfigV1,
) -> anyhow::Result<BTreeMap<String, ReconciliationMarkoutV1>> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open M0 markout CSV {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M0 markout CSV is empty")?;
    let columns = trading_infra::storage::csv::parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let required = [
        "schema_version",
        "feature_version",
        "protocol_hash",
        "settlement_id",
        "sample_id",
        "event_cluster_id",
        "sample_time",
        "target_markout_time",
        "actual_markout_time",
        "settlement_price_source",
        "lag_ms",
        "timely",
        "strike_price",
        "settlement_price",
        "outcome",
        "raw_structural_up_probability",
        "context_json",
    ];
    ensure!(
        required.iter().all(|name| indexes.contains_key(name)),
        "M0 markout CSV is missing reconciliation columns"
    );

    let mut rows = BTreeMap::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some("ten_minute_pricing_markout.v4")
            || get("feature_version") != Some(config.expected_feature_version.as_str())
            || get("protocol_hash") != Some(config.expected_protocol_hash.as_str())
            || get("settlement_price_source") != Some("AggTradeLast")
            || get("timely") != Some("true")
        {
            continue;
        }
        let sample_time_ms = parse_dataset_timestamp(required_csv(get("sample_time"))?)?;
        let target_ms = parse_dataset_timestamp(required_csv(get("target_markout_time"))?)?;
        let evidence_ts_ms = parse_dataset_timestamp(required_csv(get("actual_markout_time"))?)?;
        if evidence_ts_ms > cutoff_ms {
            continue;
        }
        let context: TenMinutePricingContextV1 =
            serde_json::from_str(required_csv(get("context_json"))?)?;
        let elapsed_ms = sample_time_ms.saturating_sub(context.base.window_start_ms);
        if !(0..ONE_MINUTE_MS).contains(&elapsed_ms)
            || elapsed_ms > config.sample_capture_max_delay_ms
        {
            continue;
        }
        let outcome = required_csv(get("outcome"))?;
        let (actual_up, flat) = match outcome {
            "WIN" => (1.0, false),
            "LOSS" => (0.0, false),
            "FLAT" => (0.0, true),
            _ => continue,
        };
        let external_id = required_csv(get("settlement_id"))?;
        let settlement_id = if external_id.starts_with("ten_minute_pricing:") {
            external_id.to_string()
        } else {
            format!("ten_minute_pricing:{external_id}")
        };
        let row = ReconciliationMarkoutV1 {
            settlement_id: settlement_id.clone(),
            sample_id: required_csv(get("sample_id"))?.to_string(),
            event_cluster_id: required_csv(get("event_cluster_id"))?.to_string(),
            sample_time_ms,
            target_ms,
            evidence_ts_ms,
            source: required_csv(get("settlement_price_source"))?.to_string(),
            lag_ms: required_csv(get("lag_ms"))?.parse()?,
            strike_price: required_csv(get("strike_price"))?.parse()?,
            settlement_price: required_csv(get("settlement_price"))?.parse()?,
            actual_up,
            flat,
            raw_structural_up_probability: required_csv(get("raw_structural_up_probability"))?
                .parse()?,
            feature_version: required_csv(get("feature_version"))?.to_string(),
            protocol_hash: required_csv(get("protocol_hash"))?.to_string(),
        };
        ensure!(
            rows.insert(settlement_id.clone(), row).is_none(),
            "duplicate M0 markout settlement id {settlement_id}"
        );
    }
    Ok(rows)
}

fn reconciliation_differences(core: &M0CoreRowV1, csv: &ReconciliationMarkoutV1) -> Vec<String> {
    let mut fields = Vec::new();
    compare_field(
        &mut fields,
        "settlement_id",
        core.settlement_id == csv.settlement_id,
    );
    compare_field(&mut fields, "sample_id", core.sample_id == csv.sample_id);
    compare_field(
        &mut fields,
        "event_cluster_id",
        core.event_cluster_id == csv.event_cluster_id,
    );
    compare_field(
        &mut fields,
        "sample_time_ms",
        core.sample_time_ms == csv.sample_time_ms,
    );
    compare_field(&mut fields, "target_ms", core.target_ms == csv.target_ms);
    compare_field(
        &mut fields,
        "evidence_ts_ms",
        core.evidence_ts_ms == csv.evidence_ts_ms,
    );
    compare_field(
        &mut fields,
        "settlement_source",
        core.settlement_source == csv.source,
    );
    compare_field(
        &mut fields,
        "settlement_lag_ms",
        core.settlement_lag_ms == csv.lag_ms,
    );
    compare_field(
        &mut fields,
        "strike_price",
        same_contract_price(core.strike_price, csv.strike_price),
    );
    compare_field(
        &mut fields,
        "settlement_price",
        same_contract_price(core.settlement_price, csv.settlement_price),
    );
    compare_field(&mut fields, "actual_up", core.actual_up == csv.actual_up);
    compare_field(&mut fields, "flat", core.flat == csv.flat);
    compare_field(
        &mut fields,
        "raw_structural_up_probability",
        (core.raw_structural_up_probability - csv.raw_structural_up_probability).abs() <= 1e-8,
    );
    compare_field(
        &mut fields,
        "feature_version",
        core.feature_version == csv.feature_version,
    );
    compare_field(
        &mut fields,
        "protocol_hash",
        core.protocol_hash == csv.protocol_hash,
    );
    fields
}

fn compare_field(fields: &mut Vec<String>, name: &str, matches: bool) {
    if !matches {
        fields.push(name.to_string());
    }
}

pub(super) fn required_csv(value: Option<&str>) -> anyhow::Result<&str> {
    value
        .filter(|value| !value.trim().is_empty())
        .context("M0 reconciliation CSV field is missing")
}

fn parse_dataset_timestamp(value: &str) -> anyhow::Result<i64> {
    value.parse::<i64>().or_else(|_| {
        chrono::DateTime::parse_from_rfc3339(value)
            .map(|timestamp| timestamp.timestamp_millis())
            .map_err(|error| anyhow::anyhow!(error))
    })
}

#[derive(Debug)]
struct SqliteM0JoinedRow {
    settlement_id: String,
    state: String,
    adapter_version: String,
    payload_version: String,
    target_ts_ms: i64,
    price_protocol: String,
    payload_json: String,
    evidence: Option<M0CoreEvidenceV1>,
    result: Option<M0CoreResultIdentityV1>,
}

impl SqliteM0JoinedRow {
    fn decode_task(&self) -> anyhow::Result<M0CoreTaskV1> {
        let payload: SqliteTenMinutePayloadV1 = serde_json::from_str(&self.payload_json)?;
        Ok(M0CoreTaskV1 {
            settlement_id: self.settlement_id.clone(),
            state: self.state.clone(),
            adapter_version: self.adapter_version.clone(),
            payload_version: self.payload_version.clone(),
            target_ts_ms: self.target_ts_ms,
            price_protocol: self.price_protocol.clone(),
            payload: M0CorePayloadV1 {
                feature_version: payload.feature_version,
                protocol_hash: payload.protocol_hash,
                sample_id: payload.sample_id,
                event_cluster_id: payload.event_cluster_id,
                sample_time_ms: payload.sample_time_ms,
                target_settlement_ms: payload.target_settlement_ms,
                entry_price: payload.entry_price,
                strike_price: payload.strike_price,
                raw_structural_up_probability: payload
                    .estimate
                    .raw_structural_up_probability
                    .unwrap_or(f64::NAN),
                context: payload.context,
            },
        })
    }
}

#[derive(Debug, Deserialize)]
struct SqliteTenMinutePayloadV1 {
    #[serde(default)]
    feature_version: String,
    #[serde(default)]
    protocol_hash: String,
    sample_id: String,
    event_cluster_id: String,
    sample_time_ms: i64,
    target_settlement_ms: i64,
    entry_price: f64,
    strike_price: f64,
    context: TenMinutePricingContextV1,
    estimate: SqliteTenMinuteEstimateV1,
}

#[derive(Debug, Deserialize)]
struct SqliteTenMinuteEstimateV1 {
    raw_structural_up_probability: Option<f64>,
}

fn validate_sqlite_schema(connection: &Connection) -> anyhow::Result<()> {
    for table in [
        "settlement_tasks",
        "settlement_evidence",
        "settlement_results",
    ] {
        let present = connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |_| Ok(()),
            )
            .optional()?;
        ensure!(present.is_some(), "M0 SQLite is missing table {table}");
    }
    Ok(())
}

fn high_water(connection: &Connection, table: &str) -> anyhow::Result<i64> {
    let sql = format!("SELECT COALESCE(MAX(rowid), 0) FROM {table}");
    connection
        .query_row(&sql, [], |row| row.get(0))
        .map_err(Into::into)
}

fn high_water_before(connection: &Connection, table: &str, cutoff_ms: i64) -> anyhow::Result<i64> {
    let sql = format!("SELECT COALESCE(MAX(rowid), 0) FROM {table} WHERE created_at_ms <= ?1");
    connection
        .query_row(&sql, [cutoff_ms], |row| row.get(0))
        .map_err(Into::into)
}

fn required_joined<T>(value: Option<T>) -> rusqlite::Result<T> {
    value.ok_or_else(|| {
        rusqlite::Error::InvalidColumnType(
            0,
            "joined settlement field".to_string(),
            rusqlite::types::Type::Null,
        )
    })
}
