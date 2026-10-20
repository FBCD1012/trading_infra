//! Prospective sidecar. Requires the existing continuous collector; never fits or trades.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
pub mod cli;
mod decision;
mod input;
mod reporting;
pub use input::FrozenState;
mod recorder;
pub use recorder::{LiveOos, load_persisted_evidence_state};
pub const PROTOCOL: &str = "continuous_state_future_oos.v2";

fn prospective(started: i64, start: i64, producer_decision: i64, decision: i64) -> Result<()> {
    ensure!(
        started > 0
            && started < start
            && start % 600000 == 0
            && (start + 181000..=start + 182000).contains(&producer_decision)
            && (producer_decision..=start + 182000).contains(&decision),
        "STATE_OOS_NOT_PROSPECTIVE_OR_LATE"
    );
    Ok(())
}
fn source_ready(report: &Value, now: i64) -> Result<()> {
    ensure!(
        report["schema_version"] == "continuous_depth_collection.v2"
            && report["actionable"] == false,
        "STATE_OOS_SOURCE_PROTOCOL"
    );
    for (label, t) in [
        ("REPORT", &report["updated_at_ms"]),
        ("RECEIPT", &report["stats"]["last_receipt_ms"]),
    ] {
        let t = t.as_i64().context("STATE_OOS_SOURCE_CLOCK")?;
        ensure!(
            t > 0 && t <= now && now - t <= 30000,
            "STATE_OOS_SOURCE_{label}_STALE"
        );
    }
    ensure!(
        matches!(
            report["runtime_status"].as_str(),
            Some("COLLECTING" | "PREDICTED" | "RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW")
        ),
        "STATE_OOS_SOURCE_NOT_READY:{}",
        report["runtime_status"]
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn opportunity_filter_is_symmetric_inclusive_and_never_rounds_for_admission() {
        for (p, direction) in [(0.56, "UP"), (0.44, "DOWN"), (1., "UP"), (0., "DOWN")] {
            let d = super::decision::opportunity(p).unwrap();
            assert_eq!(d["selected"], true);
            assert_eq!(d["direction"], direction);
            assert_eq!(d["actionable"], false);
        }
        for p in [
            0.5,
            0.5599999,
            0.4400001,
            f64::from_bits(0.56f64.to_bits() - 1),
            f64::from_bits(0.44f64.to_bits() + 1),
        ] {
            let d = super::decision::opportunity(p).unwrap();
            assert_eq!(d["selected"], false);
            assert!(d["direction"].is_null());
        }
        for p in [f64::NAN, f64::INFINITY, -0.01, 1.01] {
            assert!(super::decision::opportunity(p).is_err());
        }
    }

    #[test]
    fn collector_growth_distinguishes_progress_stale_missing_and_reset() {
        let baseline = json!({"training_progress":{"trade":{"settled":160},"continuous":{"settled":129}},
            "process_progress":{"paired":22}});
        let current = json!({"runtime_status":"COLLECTING","updated_at_ms":100000,
            "training_progress":{"trade":{"settled":163,"pending":1},"continuous":{"settled":131,"pending":1}},
            "process_progress":{"paired":23,"pending":0}});
        let c = super::reporting::collection(&current, &baseline, true);
        assert_eq!(c["trade"]["added"], 3);
        assert_eq!(c["continuous"]["added"], 2);
        assert_eq!(c["process"]["added"], 1);
        assert_eq!(
            super::reporting::collection(&current, &baseline, false)["status"],
            "SOURCE_BLOCKED"
        );
        assert!(
            super::reporting::collection(&json!({}), &baseline, false)["trade"]["added"].is_null()
        );
        let reset = super::reporting::collection(&baseline, &current, true);
        assert_eq!(reset["trade"]["counter_reset"], true);
        assert!(reset["trade"]["added"].is_null());
    }

    #[test]
    fn session_hides_old_and_filtered_opportunities_but_keeps_all_samples() {
        use std::collections::BTreeMap;
        let started = 1_799_999;
        let mut predictions = BTreeMap::new();
        let mut settlements = BTreeMap::new();
        for (t, p, process) in [
            (1_200_000, 0.9, 1_199_999),
            (1_800_000, 0.6, started),
            (2_400_000, 0.53, started),
        ] {
            predictions.insert(
                t,
                json!({"window_start_ms":t,"target_ms":t+600000,
                "process_started_ms":process,"state":{"probability":p,"prior":0.5,"weight":0.0},
                "opportunity":super::decision::opportunity(p).unwrap(),"depth_eligible":true}),
            );
            settlements.insert(
                t,
                json!({"status":"VALID","actual_up":true,"price":101,"strike_price":100}),
            );
        }
        let s = super::reporting::session(&predictions, &settlements, started, 3_100_000, true)
            .unwrap();
        assert_eq!(s["predictions"], 2);
        assert_eq!(s["scored"], 2);
        assert_eq!(s["filtered"], 1);
        assert_eq!(s["selected_scored"], 1);
        assert_eq!(s["all"]["samples"], 2);
        assert_eq!(s["selected"]["samples"], 1);
        assert!(s["active_opportunity"].is_null());
        assert_eq!(s["latest_settlement"]["window_start_ms"], 1_800_000);
        assert_eq!(predictions.len(), 3);
        assert_eq!(settlements.len(), 3);
        let new_session =
            super::reporting::session(&predictions, &settlements, 3_100_001, 3_100_002, true)
                .unwrap();
        assert_eq!(new_session["predictions"], 0);
        assert!(new_session["latest_settlement"].is_null());
    }

    #[test]
    fn session_never_reuses_an_old_opportunity_after_filter_expiry_or_source_failure() {
        use std::collections::BTreeMap;
        let t = 1_800_000;
        let mut predictions = BTreeMap::from([(
            t,
            json!({"window_start_ms":t,"target_ms":t+600000,
            "process_started_ms":t-1,"state":{"probability":0.65,"prior":0.5,"weight":0.0},
            "opportunity":super::decision::opportunity(0.65).unwrap(),"evidence":{"large_raw":"disk only"}}),
        )]);
        let settlements = BTreeMap::new();
        assert!(
            super::reporting::session(&predictions, &settlements, t - 1, t + 182000, true).unwrap()
                ["active_opportunity"]["evidence"]
                .is_null(),
            "heartbeat must not republish large phase evidence"
        );
        assert_eq!(
            super::reporting::session(&predictions, &settlements, t - 1, t + 182000, true).unwrap()
                ["active_opportunity"]["opportunity"]["direction"],
            "UP"
        );
        for (now, healthy) in [(t + 182000, false), (t + 600000, true)] {
            assert!(
                super::reporting::session(&predictions, &settlements, t - 1, now, healthy).unwrap()
                    ["active_opportunity"]
                    .is_null()
            );
        }
        predictions.insert(
            t + 600000,
            json!({"window_start_ms":t+600000,"target_ms":t+1200000,
            "process_started_ms":t-1,"state":{"probability":0.54},
            "opportunity":super::decision::opportunity(0.54).unwrap()}),
        );
        assert!(
            super::reporting::session(&predictions, &settlements, t - 1, t + 782000, true).unwrap()
                ["active_opportunity"]
                .is_null()
        );
    }
    #[test]
    fn prospective_never_backfills_startup_restart_or_missed_deadline() {
        let t = 1200000;
        assert!(prospective(t - 1, t, t + 181010, t + 181020).is_ok());
        for (started, producer, decision) in [
            (t, t + 181010, t + 181020),
            (t + 1000, t + 181010, t + 181020),
            (t - 1, t + 181010, t + 182001),
            (t - 1, t + 181010, t + 181009),
            (t - 1, t + 180999, t + 181010),
            (t - 1, t + 182001, t + 182001),
        ] {
            assert!(prospective(started, t, producer, decision).is_err());
        }
        assert!(prospective(t - 1, t + 1, t + 181011, t + 181020).is_err());
    }
    #[test]
    fn report_liveness_is_not_market_freshness() {
        let now = 1200000;
        let good = json!({"schema_version":"continuous_depth_collection.v2", "actionable":false,
            "runtime_status":"COLLECTING", "updated_at_ms":now-100,
            "stats":{"last_receipt_ms":now-100}});
        assert!(source_ready(&good, now).is_ok());
        for (field, value) in [
            ("updated_at_ms", json!(now - 30001)),
            ("updated_at_ms", json!(now + 1)),
            ("runtime_status", json!("STOPPED")),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            assert!(source_ready(&bad, now).is_err());
        }
        let mut bad = good.clone();
        bad["stats"]["last_receipt_ms"] = json!(now - 30001);
        assert!(source_ready(&bad, now).is_err());
    }
}
