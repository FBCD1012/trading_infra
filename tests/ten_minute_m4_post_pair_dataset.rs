use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use trading_system::research::ten_minute_m4::{
    M4PostPairDatasetConfig, build_m4_post_pair_dataset, validate_m4_post_pair_dataset,
};

#[test]
fn post_pair_label_starts_at_m3_and_settles_600_seconds_later() {
    let fixture = Fixture::new("label");
    fixture.write_complete_event("event-a", 1_000_000, 64_000.0, 64_100.0);

    let dataset = build_m4_post_pair_dataset(
        &fixture.oos_path,
        &fixture.pricing_path,
        &M4PostPairDatasetConfig::default(),
    )
    .expect("build post-pair dataset");

    validate_m4_post_pair_dataset(&dataset).expect("validate post-pair dataset");
    assert_eq!(dataset.rows.len(), 1);
    let row = &dataset.rows[0];
    assert_eq!(row.activated_at_ms, 1_000_000);
    assert_eq!(row.target_settlement_ms, 1_600_000);
    assert_eq!(row.target_settlement_ms, row.activated_at_ms + 600_000);
    assert_eq!(row.strike_price, 64_000.0);
    assert_eq!(row.settlement_price, 64_100.0);
    assert_eq!(row.m2_z_up_probability, 0.52);
    assert_eq!(row.m2_momentum_up_probability, 0.55);
    assert_eq!(row.m3_up_probability, 0.61);
    assert!(row.actual_up);
    assert!(!row.actionable);
}

#[test]
fn post_pair_dataset_requires_all_frozen_oos_probabilities() {
    let fixture = Fixture::new("requires-all");
    fixture.write_event_rows("event-a", 1_000_000, false);
    fixture.write_price_rows(1_000_000, 64_000.0, 1_600_000, 64_100.0);

    let dataset = build_m4_post_pair_dataset(
        &fixture.oos_path,
        &fixture.pricing_path,
        &M4PostPairDatasetConfig::default(),
    )
    .expect("build post-pair dataset");

    assert!(dataset.rows.is_empty());
    assert_eq!(
        dataset
            .manifest
            .rejection_counts
            .get("missing_phase_probability"),
        Some(&1)
    );
}

#[test]
fn post_pair_dataset_rejects_late_or_flat_labels() {
    let fixture = Fixture::new("reject-label");
    fixture.write_event_rows("event-late", 1_000_000, true);
    fixture.write_event_rows("event-flat", 2_000_000, true);
    fixture.write_price_rows(1_000_000, 64_000.0, 1_606_000, 64_100.0);
    fixture.write_price_rows(2_000_000, 65_000.0, 2_600_000, 65_000.0);

    let dataset = build_m4_post_pair_dataset(
        &fixture.oos_path,
        &fixture.pricing_path,
        &M4PostPairDatasetConfig::default(),
    )
    .expect("build post-pair dataset");

    assert!(dataset.rows.is_empty());
    assert_eq!(
        dataset
            .manifest
            .rejection_counts
            .get("late_settlement_price"),
        Some(&1)
    );
    assert_eq!(
        dataset.manifest.rejection_counts.get("flat_settlement"),
        Some(&1)
    );
}

struct Fixture {
    root: PathBuf,
    oos_path: PathBuf,
    pricing_path: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "m4-post-pair-dataset-{name}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create fixture root");
        let oos_path = root.join("m2_future_oos_events_v2.csv");
        let pricing_path = root.join("ten_minute_pricing_samples_v4.csv");
        fs::write(
            &oos_path,
            "candidate,model_version,event_cluster_id,observation_time_ms,target_settlement_ms,up_probability,actual_up,session,volatility_regime,actionable\n",
        )
        .expect("write OOS header");
        fs::write(
            &pricing_path,
            "schema_version,event_cluster_id,sample_time,current_price,pricing_ready\n",
        )
        .expect("write pricing header");
        Self {
            root,
            oos_path,
            pricing_path,
        }
    }

    fn write_complete_event(
        &self,
        event_id: &str,
        activated_at_ms: i64,
        strike_price: f64,
        settlement_price: f64,
    ) {
        self.write_event_rows(event_id, activated_at_ms, true);
        self.write_price_rows(
            activated_at_ms,
            strike_price,
            activated_at_ms + 600_000,
            settlement_price,
        );
    }

    fn write_event_rows(&self, event_id: &str, activated_at_ms: i64, include_m3: bool) {
        append(
            &self.oos_path,
            &format!(
                "m2_z_only.v2,z-v2,{event_id},{},1900000,0.52,true,asia,low,false\n",
                activated_at_ms - 60_000
            ),
        );
        append(
            &self.oos_path,
            &format!(
                "m2_z_momentum.v2,momentum-v2,{event_id},{},1900000,0.55,true,asia,low,false\n",
                activated_at_ms - 60_000
            ),
        );
        if include_m3 {
            append(
                &self.oos_path,
                &format!(
                    "m3_distance_shadow.v2,m3-v2,{event_id},{activated_at_ms},1900000,0.61,true,asia,low,false\n"
                ),
            );
        }
    }

    fn write_price_rows(
        &self,
        activation_time_ms: i64,
        strike_price: f64,
        settlement_time_ms: i64,
        settlement_price: f64,
    ) {
        append(
            &self.pricing_path,
            &format!(
                "ten_minute_pricing_sample.v4,pricing-{activation_time_ms},{},{strike_price},true\n",
                rfc3339(activation_time_ms)
            ),
        );
        append(
            &self.pricing_path,
            &format!(
                "ten_minute_pricing_sample.v4,pricing-{settlement_time_ms},{},{settlement_price},true\n",
                rfc3339(settlement_time_ms)
            ),
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn append(path: &Path, value: &str) {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open fixture for append");
    file.write_all(value.as_bytes()).expect("append fixture");
}

fn rfc3339(timestamp_ms: i64) -> String {
    use chrono::{TimeZone, Utc};
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .expect("valid timestamp")
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
