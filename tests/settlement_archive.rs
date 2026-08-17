use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use trading_system::{
    config::{Config, SettlementLane, SettlementLaneMode},
    settlement::{archive_kernel_legacy_pending_files, known_legacy_pending_files},
};

fn root(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "settlement-archive-{label}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn write_pending(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "[]\n").unwrap();
}

fn set_mode(config: &mut Config, lane: SettlementLane, mode: SettlementLaneMode) {
    match lane {
        SettlementLane::TenMinutePricing => config.settlement.lanes.ten_minute_pricing = mode,
        SettlementLane::PolyTwoLeg => config.settlement.lanes.poly_two_leg = mode,
        SettlementLane::CrossMarketProbability => {
            config.settlement.lanes.cross_market_probability = mode
        }
        SettlementLane::AlphaContext => config.settlement.lanes.alpha_context = mode,
        SettlementLane::AlphaPaper => config.settlement.lanes.alpha_paper = mode,
        SettlementLane::Microstructure => config.settlement.lanes.microstructure = mode,
        SettlementLane::CrowdEntryForecast => config.settlement.lanes.crowd_entry_forecast = mode,
    }
}

fn configure_known_paths(config: &mut Config, root: &Path) -> Vec<PathBuf> {
    config.ten_minute_pricing.pending_path = root.join("ten-minute.json").display().to_string();
    config.poly_two_leg_research.pending_path = root.join("two-leg.json").display().to_string();
    config.cross_market_probability.pending_path =
        root.join("cross-market.json").display().to_string();
    config.alert.alpha_context_markouts_csv_path =
        root.join("alpha-context.csv").display().to_string();
    config.alert.alpha_paper_settlement_csv_path =
        root.join("alpha-paper.csv").display().to_string();
    config.alert.microstructure_markouts_csv_path =
        root.join("microstructure.csv").display().to_string();
    vec![
        PathBuf::from(&config.ten_minute_pricing.pending_path),
        PathBuf::from(&config.poly_two_leg_research.pending_path),
        PathBuf::from(&config.cross_market_probability.pending_path),
        PathBuf::from(format!(
            "{}.pending.json",
            config.alert.alpha_context_markouts_csv_path
        )),
        PathBuf::from(format!(
            "{}.pending.json",
            config.alert.alpha_paper_settlement_csv_path
        )),
        PathBuf::from(format!(
            "{}.pending.json",
            config.alert.microstructure_markouts_csv_path
        )),
    ]
}

#[test]
fn archive_selects_only_known_kernel_pending_files_and_verifies_tar_before_removal() {
    let root = root("known");
    let sources = root.join("sources");
    let resets = root.join("artifacts/runtime_resets");
    let mut config = Config::default();
    let known = configure_known_paths(&mut config, &sources);
    for lane in SettlementLane::ALL {
        set_mode(&mut config, lane, SettlementLaneMode::Kernel);
    }
    for path in &known {
        write_pending(path);
    }
    let unknown = sources.join("do-not-touch.pending.json");
    write_pending(&unknown);

    let selected = known_legacy_pending_files(&config);
    assert_eq!(selected.len(), 6);
    assert_eq!(
        selected
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>(),
        known
    );

    let archived = archive_kernel_legacy_pending_files(&config, &resets, "run-safe")
        .unwrap()
        .expect("archive");
    assert_eq!(archived.files.len(), 6);
    assert!(archived.archive_path.exists());
    assert!(archived.run_dir.starts_with(&resets));
    assert!(unknown.exists());
    assert!(known.iter().all(|path| !path.exists()));
    assert!(
        archived
            .files
            .iter()
            .all(|file| archived.run_dir.join(&file.archived_name).exists())
    );
    let status = Command::new("tar")
        .arg("-tzf")
        .arg(&archived.archive_path)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(archived.event_path.exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn archive_failure_leaves_originals_untouched() {
    let root = root("failure");
    let sources = root.join("sources");
    let mut config = Config::default();
    let known = configure_known_paths(&mut config, &sources);
    set_mode(
        &mut config,
        SettlementLane::AlphaPaper,
        SettlementLaneMode::Kernel,
    );
    write_pending(&known[4]);
    let invalid_resets_root = root.join("not-a-directory");
    fs::create_dir_all(&root).unwrap();
    fs::write(&invalid_resets_root, "blocked").unwrap();

    assert!(
        archive_kernel_legacy_pending_files(&config, &invalid_resets_root, "run-fail").is_err()
    );
    assert!(known[4].exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn archive_leaves_legacy_and_shadow_lane_files_in_place() {
    let root = root("ownership");
    let sources = root.join("sources");
    let resets = root.join("resets");
    let mut config = Config::default();
    let known = configure_known_paths(&mut config, &sources);
    set_mode(
        &mut config,
        SettlementLane::TenMinutePricing,
        SettlementLaneMode::Kernel,
    );
    set_mode(
        &mut config,
        SettlementLane::AlphaPaper,
        SettlementLaneMode::Shadow,
    );
    set_mode(
        &mut config,
        SettlementLane::Microstructure,
        SettlementLaneMode::Legacy,
    );
    write_pending(&known[0]);
    write_pending(&known[4]);
    write_pending(&known[5]);

    let archived = archive_kernel_legacy_pending_files(&config, &resets, "run-ownership")
        .unwrap()
        .expect("kernel archive");

    assert_eq!(archived.files.len(), 1);
    assert_eq!(archived.files[0].lane, SettlementLane::TenMinutePricing);
    assert!(!known[0].exists());
    assert!(known[4].exists(), "shadow pending must remain");
    assert!(known[5].exists(), "legacy pending must remain");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn archive_rejects_broad_directory_glob_and_unsafe_run_id() {
    let root = root("unsafe");
    let resets = root.join("resets");
    let mut config = Config::default();
    set_mode(
        &mut config,
        SettlementLane::TenMinutePricing,
        SettlementLaneMode::Kernel,
    );
    config.ten_minute_pricing.pending_path = root.display().to_string();
    fs::create_dir_all(&root).unwrap();
    assert!(archive_kernel_legacy_pending_files(&config, &resets, "run-dir").is_err());

    config.ten_minute_pricing.pending_path = root.join("*.json").display().to_string();
    assert!(archive_kernel_legacy_pending_files(&config, &resets, "run-glob").is_err());

    config.ten_minute_pricing.pending_path = root.join("pending.json").display().to_string();
    write_pending(Path::new(&config.ten_minute_pricing.pending_path));
    assert!(archive_kernel_legacy_pending_files(&config, &resets, "../escape").is_err());
    assert!(Path::new(&config.ten_minute_pricing.pending_path).exists());

    let _ = fs::remove_dir_all(root);
}
