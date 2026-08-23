use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trading_infra::settlement_csv::CsvDeliveryIndex;

use crate::settlement::SettlementCompatibilityContract;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct CsvSettlementResult {
    pub fields: Vec<String>,
    pub compatibility: SettlementCompatibilityContract,
}

pub(super) struct CsvSettlementSink {
    path: PathBuf,
    id_columns: &'static [&'static str],
    delivery_index: CsvDeliveryIndex,
}

impl CsvSettlementSink {
    pub(super) fn new(path: PathBuf, id_columns: &'static [&'static str]) -> Self {
        Self {
            path,
            id_columns,
            delivery_index: CsvDeliveryIndex::default(),
        }
    }

    pub(super) fn deliver_once(
        &mut self,
        key: &str,
        deliver: impl FnOnce(&Path) -> anyhow::Result<()>,
    ) -> anyhow::Result<bool> {
        self.delivery_index
            .deliver_once(&self.path, self.id_columns, key, || deliver(&self.path))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::settlement::{SettlementCompatibilityContract, SettlementId};

    use super::{CsvSettlementResult, CsvSettlementSink};

    #[test]
    fn csv_settlement_result_preserves_existing_json_schema() {
        let result = CsvSettlementResult {
            fields: vec!["schema.v1".into(), "sample-1".into()],
            compatibility: SettlementCompatibilityContract {
                settlement_id: SettlementId::new(
                    crate::config::SettlementLane::AlphaContext,
                    "sample-1",
                )
                .unwrap(),
                price: 65_000.0,
                outcome: "WIN".into(),
                lag_ms: 125,
                mfe_bps: Some(3.0),
                mae_bps: Some(-2.0),
            },
        };

        let value = serde_json::to_value(result).unwrap();
        assert_eq!(value["fields"][1], "sample-1");
        assert_eq!(value["compatibility"]["price"], 65_000.0);
        assert_eq!(value.as_object().unwrap().len(), 2);
    }

    #[test]
    fn csv_settlement_sink_delivers_each_identity_once() {
        let path = std::env::temp_dir().join(format!(
            "runtime-settlement-sink-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut sink = CsvSettlementSink::new(path.clone(), &["settlement_id"]);

        let first = sink
            .deliver_once("sample-1", |path| {
                fs::write(path, "settlement_id\nsample-1\n")?;
                Ok(())
            })
            .unwrap();
        let second = sink
            .deliver_once("sample-1", |_| panic!("duplicate delivery must not run"))
            .unwrap();

        assert!(!first);
        assert!(second);
        let _ = fs::remove_file(path);
    }
}
