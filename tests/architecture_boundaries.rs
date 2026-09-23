use std::{fs, path::Path};

#[test]
fn feed_processing_measurements_and_age_gates_remain_separate() {
    let driver = include_str!("../crates/trading-runtime/src/liquidity_driver.rs");
    for assignment in [
        "state.processing_timings.depth = Some(processing.finish())",
        "state.processing_timings.agg_trade = processing.map(ProcessingStarted::finish)",
        "state.processing_timings.book_ticker = Some(processing.finish())",
    ] {
        assert!(
            driver.contains(assignment),
            "missing driver measurement: {assignment}"
        );
    }
    let snapshot = include_str!("../crates/trading-runtime/src/liquidity_engine_snapshot.rs");
    assert!(snapshot.contains("state.processing_timings.apply_to("));
    let core = include_str!("../crates/trading-core/src/liquidity_engine.rs");
    assert!(core.contains(".max_event_age_ms()"));
    assert!(core.contains("feed.event_age_ms()"));
}

#[test]
fn liquidity_driver_never_waits_for_depth_rest_in_select_loop() {
    let driver = include_str!("../crates/trading-runtime/src/liquidity_driver.rs");
    let select_loop = driver
        .split("let driver_task =")
        .nth(1)
        .expect("driver task");
    assert!(
        !select_loop.contains(".fetch_depth_snapshot("),
        "depth resync must run off the feed-consumption loop"
    );
}

#[test]
fn depth_recovery_replays_through_business_pipeline_and_resets_wall_evidence() {
    let driver = include_str!("../crates/trading-runtime/src/liquidity_driver.rs");
    assert!(driver.contains("Some(depth_event) = next_depth_update("));
    assert!(driver.contains("DepthIngressEvent::RecoverySnapshot(snapshot)"));
    let ingest = include_str!("../crates/trading-runtime/src/liquidity_ingest.rs");
    assert!(ingest.contains("MarketFrameSourceV1::RestStateRecovery"));
    assert!(ingest.contains("DepthIngressEvent::RecoverySnapshot("));
    let start = driver
        .split("// Never publish the old book")
        .nth(1)
        .unwrap()
        .split("if agg_trade_recovery_needed")
        .next()
        .unwrap();
    assert!(start.contains("analysis_worker.reset()"));
    let analysis = include_str!("../crates/trading-runtime/src/liquidity_depth_analysis.rs");
    assert!(analysis.contains("engine.reset_after_reconnect("));
    assert!(analysis.contains("self.state.trade_buffer ="));
    assert!(start.contains("state.last_depth_delta_tape_at = None"));
    let worker = include_str!("../crates/trading-runtime/src/path_risk_v2_worker.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    assert!(worker.contains("self.sender.try_send("));
    assert!(!worker.contains("self.sender.send("));
}

#[test]
fn liquidity_driver_never_runs_research_persistence_in_select_loop() {
    let driver = include_str!("../crates/trading-runtime/src/liquidity_driver.rs");
    assert!(
        !driver.contains("recorder.checkpoint()")
            && !driver.contains("recorder.observe_runtime_sample(")
            && !driver.contains("recorder.record_runtime_tick("),
        "all research CSV/checkpoint work must have a separate ordered owner"
    );
}

fn rust_sources(root: &Path, output: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(root).expect("read source directory") {
        let path = entry.expect("read source entry").path();
        if path.is_dir() {
            rust_sources(&path, output);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            output.push(path);
        }
    }
}

fn production_line_count(source: &str) -> usize {
    source
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(source)
        .lines()
        .count()
}

#[test]
fn liquidity_compute_observability_is_woven_at_driver_boundaries() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let driver = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_driver.rs"))
        .expect("liquidity driver source");
    let policy =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_driver_policy.rs"))
            .expect("liquidity driver policy source");

    assert!(
        driver.contains("fn compute_engine_snapshot("),
        "engine snapshot calculation must have one observed orchestration boundary"
    );
    assert_eq!(
        driver.matches("build_engine_snapshot_with_policy(").count(),
        1,
        "the pure engine builder may only be called inside the observed wrapper"
    );
    assert!(
        driver.contains("engine_snapshot_operation(") && driver.contains("engine_snapshot_output("),
        "engine snapshot wrapper must project typed input and output metadata"
    );
    assert!(
        driver.contains("wall_snapshot_operation(") && driver.contains("wall_snapshot_output("),
        "Wall V2 snapshot construction must use the shared compute observer"
    );
    assert!(
        !policy.contains("feature.compute.completed"),
        "the legacy ad-hoc compute event must not duplicate the typed lifecycle"
    );
}

#[test]
fn workspace_packages_share_one_release_version() {
    fn package_version(manifest: &str) -> Option<&str> {
        let mut in_package = false;
        for line in manifest.lines().map(str::trim) {
            if line == "[package]" {
                in_package = true;
                continue;
            }
            if in_package && line.starts_with('[') {
                return None;
            }
            if in_package {
                if let Some(value) = line.strip_prefix("version = \"") {
                    return value.strip_suffix('"');
                }
            }
        }
        None
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifests = [
        "Cargo.toml",
        "crates/trading-core/Cargo.toml",
        "crates/trading-infra/Cargo.toml",
        "crates/trading-runtime/Cargo.toml",
        "crates/trading-research/Cargo.toml",
    ];
    let root_manifest = fs::read_to_string(root.join(manifests[0])).expect("read root manifest");
    let release_version = package_version(&root_manifest).expect("root package version");
    for relative in manifests {
        let manifest = fs::read_to_string(root.join(relative)).expect("read Cargo manifest");
        assert_eq!(
            package_version(&manifest),
            Some(release_version),
            "{relative} does not share workspace release version {release_version}"
        );
    }
}

#[test]
fn release_workflow_bounds_test_link_artifact_size() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workflow = fs::read_to_string(root.join(".github/workflows/release-gates.yml"))
        .expect("read release workflow");
    assert!(
        workflow.contains("CARGO_PROFILE_TEST_DEBUG: 0"),
        "full workspace test linking must disable debug symbols on the bounded GitHub runner"
    );
}

#[test]
fn every_executable_initializes_unified_observability() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut binaries = vec![
        root.join("src/main.rs"),
        root.join("src/bin/trading_research.rs"),
    ];
    for binary_root in [
        root.join("crates/trading-infra/src/bin"),
        root.join("crates/trading-research/src/bin"),
    ] {
        for entry in fs::read_dir(binary_root).expect("read binary directory") {
            let path = entry.expect("read binary source").path();
            if path.extension().is_some_and(|extension| extension == "rs") {
                binaries.push(path);
            }
        }
    }

    for binary in binaries {
        let source = fs::read_to_string(&binary).expect("read binary source");
        assert!(
            source.contains("init_process_observability"),
            "binary does not initialize unified observability: {}",
            binary.display()
        );
    }
}

#[test]
fn market_feed_observability_is_wired_to_all_liquidity_websockets() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ingest = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_ingest.rs"))
        .expect("read liquidity ingest source");
    let driver = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_driver.rs"))
        .expect("read liquidity driver source");

    for observed_subscription in [
        "subscribe_market_stream_observed",
        "subscribe_depth_stream_observed",
        "subscribe_agg_trade_stream_observed",
        "subscribe_book_ticker_stream_observed",
        "subscribe_liquidation_order_stream_observed",
    ] {
        assert!(
            ingest.contains(observed_subscription),
            "Liquidity ingest bypasses the observed transport boundary: {observed_subscription}"
        );
    }
    for feed in [
        "MarketFeed::Futures",
        "MarketFeed::Depth",
        "MarketFeed::AggTrade",
        "MarketFeed::BookTicker",
        "MarketFeed::Liquidation",
    ] {
        assert!(
            driver.contains(feed),
            "Liquidity driver does not construct a typed observer for {feed}"
        );
    }
}

#[test]
fn direct_console_writes_do_not_exceed_the_migration_baseline() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    rust_sources(&root.join("src"), &mut sources);
    rust_sources(&root.join("crates"), &mut sources);
    let direct_writes = sources
        .iter()
        .map(|path| fs::read_to_string(path).expect("read Rust source"))
        .map(|source| source.matches("println!(").count() + source.matches("eprintln!(").count())
        .sum::<usize>();

    // Includes the explicit trace CLI renderer and observability's stderr
    // emergency fallback. Future modules must use structured events instead.
    assert!(
        direct_writes <= 376,
        "direct println!/eprintln! calls grew from the frozen migration baseline: {direct_writes}"
    );
}

#[test]
fn m2_and_m4_research_are_physically_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-research/src/ten_minute_m2/mod.rs")
            .is_file()
    );
    assert!(
        root.join("crates/trading-research/src/ten_minute_m4/mod.rs")
            .is_file()
    );
    assert!(!root.join("src/research/ten_minute_m2").exists());
    assert!(!root.join("src/research/ten_minute_m4").exists());
}

#[test]
fn m4_cli_only_exposes_retained_future_oos_workflow() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let commands =
        fs::read_to_string(root.join("crates/trading-research/src/command_cli/subcommands.rs"))
            .expect("research command definitions");
    let start = commands.find("pub enum TenMinuteM4Command").unwrap();
    let end = commands[start..]
        .find("pub enum TenMinuteM4OosCommand")
        .map(|offset| start + offset)
        .unwrap();
    let m4 = &commands[start..end];

    assert!(m4.contains("Oos"));
    for retired in [
        "Recover",
        "RecoveryStatus",
        "TrainRecovered",
        "TrainDualHead",
        "DualHeadStatus",
        "Train {",
        "Status {",
        "PhaseStructure",
    ] {
        assert!(
            !m4.contains(retired),
            "retired M4 command remains: {retired}"
        );
    }
}

#[test]
fn crowd_entry_runtime_is_physically_owned_by_trading_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-runtime/src/crowd_entry/mod.rs")
            .exists()
    );
    assert!(
        !root.join("src/crowd_entry").exists(),
        "root crate must not retain the Crowd Entry production owner"
    );
    let runtime_manifest =
        fs::read_to_string(root.join("crates/trading-runtime/Cargo.toml")).unwrap();
    assert!(!runtime_manifest.contains("trading-research"));
}

#[test]
fn app_runtime_is_physically_owned_by_trading_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(root.join("crates/trading-runtime/src/app/mod.rs").exists());
    assert!(
        !root.join("src/app").exists(),
        "root crate must not retain the App production owner"
    );
    let facade = fs::read_to_string(root.join("src/app.rs")).expect("root App facade");
    assert_eq!(facade.trim(), "pub use trading_runtime::app::*;");
}

#[test]
fn realtime_decision_family_is_physically_owned_by_trading_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for module in [
        "alert",
        "alpha",
        "features",
        "market_structure",
        "replay",
        "state",
        "strategy",
        "types",
    ] {
        assert!(
            root.join(format!("crates/trading-runtime/src/{module}"))
                .with_extension("rs")
                .exists()
                || root
                    .join(format!("crates/trading-runtime/src/{module}/mod.rs"))
                    .exists(),
            "runtime owner missing for {module}"
        );
        assert!(
            !root
                .join(format!("src/{module}"))
                .with_extension("rs")
                .is_dir()
                && !root.join(format!("src/{module}/mod.rs")).exists(),
            "root implementation remains for {module}"
        );
        let facade = fs::read_to_string(root.join(format!("src/{module}.rs")))
            .unwrap_or_else(|error| panic!("root facade missing for {module}: {error}"));
        assert_eq!(
            facade.trim(),
            format!("pub use trading_runtime::{module}::*;"),
            "root facade must remain a one-line compatibility export for {module}"
        );
    }
}

#[test]
fn path_risk_is_physically_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-research/src/ten_minute_path_risk/mod.rs")
            .is_file()
    );
    assert!(!root.join("src/research/ten_minute_path_risk").exists());
}

#[test]
fn shared_m0_contracts_are_owned_by_core_and_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let context = root.join("crates/trading-core/src/ten_minute_context.rs");
    let features = root.join("crates/trading-core/src/ten_minute_m0_probability.rs");
    let model = root.join("crates/trading-core/src/ten_minute_m0_model.rs");
    let depth = root.join("crates/trading-infra/src/depth_compact_contract.rs");
    assert!(context.is_file());
    assert!(features.is_file());
    assert!(model.is_file());
    assert!(depth.is_file());

    let root_features = fs::read_to_string(
        root.join("crates/trading-runtime/src/features/ten_minute_m0_probability.rs"),
    )
    .expect("M0 feature compatibility surface");
    assert!(root_features.contains("pub use trading_core::ten_minute_m0_probability::*;"));
    assert!(!root_features.contains("pub enum M0InternalFeature"));

    let root_model = fs::read_to_string(
        root.join("crates/trading-runtime/src/alpha/ten_minute_m0_probability.rs"),
    )
    .expect("M0 model compatibility surface");
    assert!(root_model.contains("pub use trading_core::ten_minute_m0_model::*;"));
    assert!(!root_model.contains("pub struct FrozenM0ProbabilityModelV1"));

    let root_depth = fs::read_to_string(root.join("src/liquidity/depth_compact_archive.rs"))
        .expect("depth compact compatibility surface");
    assert!(root_depth.contains("pub use trading_infra::depth_compact_archive::*;"));
    assert!(!root_depth.contains("pub struct DepthCompactSecondV1"));
}

#[test]
fn crowd_entry_joint_path_contracts_are_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (owner, compatibility, forbidden) in [
        (
            "crates/trading-core/src/crowd_entry_joint_path.rs",
            "crates/trading-runtime/src/crowd_entry/joint_path.rs",
            "pub struct JointMarketFrameV1",
        ),
        (
            "crates/trading-core/src/crowd_entry_joint_path_model.rs",
            "crates/trading-runtime/src/crowd_entry/joint_path_model.rs",
            "pub struct CrowdEntryJointPathArtifactV1",
        ),
    ] {
        assert!(root.join(owner).is_file(), "{owner}");
        let compatibility = fs::read_to_string(root.join(compatibility))
            .expect("Crowd Entry joint-path compatibility surface");
        assert!(compatibility.contains("pub use trading_core::"));
        assert!(!compatibility.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn crowd_entry_joint_path_dataset_and_validation_are_owned_by_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for module in ["calibration.rs", "dataset.rs", "walk_forward.rs"] {
        assert!(
            root.join("crates/trading-research/src/crowd_entry_joint_path")
                .join(module)
                .is_file(),
            "{module}"
        );
        assert!(
            !root
                .join("src/research/crowd_entry_joint_path")
                .join(module)
                .exists(),
            "retired façade returned: {module}"
        );
    }
}

#[test]
fn crowd_entry_joint_path_reporting_is_owned_by_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-research/src/crowd_entry_joint_path/report.rs");
    assert!(owner.is_file());
    assert!(
        !root
            .join("src/research/crowd_entry_joint_path/report.rs")
            .exists()
    );
}

#[test]
fn crowd_entry_path_inference_is_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (owner, compatibility, forbidden) in [
        (
            "crates/trading-core/src/crowd_entry_path_monte_carlo.rs",
            "crates/trading-runtime/src/crowd_entry/path_monte_carlo.rs",
            "pub struct CrowdPathTracker",
        ),
        (
            "crates/trading-core/src/crowd_entry_joint_path_monte_carlo.rs",
            "crates/trading-runtime/src/crowd_entry/joint_path_monte_carlo.rs",
            "pub fn simulate_joint_paths_with_cache(",
        ),
    ] {
        assert!(root.join(owner).is_file(), "{owner}");
        let compatibility = fs::read_to_string(root.join(compatibility))
            .expect("Crowd Entry path inference compatibility surface");
        assert!(compatibility.contains("pub use trading_core::"));
        assert!(!compatibility.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn crowd_entry_joint_path_training_is_owned_by_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-research/src/crowd_entry_joint_path/training.rs");
    assert!(owner.is_file());
    assert!(
        !root
            .join("src/research/crowd_entry_joint_path/training.rs")
            .exists()
    );
}

#[test]
fn soft_probability_calibration_is_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-core/src/probability_calibration.rs");
    assert!(owner.is_file());
    assert!(
        !root
            .join("src/research/probability_calibration.rs")
            .exists()
    );
}

#[test]
fn m0_and_lead5m_are_physically_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for module in [
        "ten_minute_m0_dataset.rs",
        "ten_minute_m0_probability.rs",
        "ten_minute_m0_validation.rs",
        "ten_minute_m0_lead5m.rs",
        "ten_minute_m0_lead5m_oos.rs",
    ] {
        assert!(
            root.join("crates/trading-research/src")
                .join(module)
                .is_file()
        );
        assert!(!root.join("src/research").join(module).exists());
    }
    assert!(
        root.join("crates/trading-research/src/ten_minute_m0_dataset")
            .is_dir()
    );
    assert!(
        root.join("crates/trading-research/src/ten_minute_m0_lead5m_oos")
            .is_dir()
    );
    assert!(!root.join("src/research/ten_minute_m0_dataset").exists());
    assert!(!root.join("src/research/ten_minute_m0_lead5m_oos").exists());
}

#[test]
fn alpha_context_research_is_physically_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-research/src/alpha_context.rs");
    assert!(owner.is_file());
    assert!(!root.join("src/research/alpha_context.rs").exists());
}

#[test]
fn cross_market_probability_report_is_physically_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-research/src/cross_market_probability.rs");
    assert!(owner.is_file());
    assert!(
        !root
            .join("src/research/cross_market_probability.rs")
            .exists()
    );
}

#[test]
fn cross_market_inference_contracts_are_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (owner, compatibility, forbidden) in [
        (
            "crates/trading-core/src/cross_market_fusion.rs",
            "crates/trading-runtime/src/alpha/cross_market_fusion.rs",
            "pub struct FrozenCrossMarketFusionModelV1",
        ),
        (
            "crates/trading-core/src/poly_markov.rs",
            "crates/trading-runtime/src/alpha/poly_markov.rs",
            "pub struct FrozenPolyMarkovModelV1",
        ),
    ] {
        assert!(root.join(owner).is_file(), "{owner}");
        let compatibility = fs::read_to_string(root.join(compatibility))
            .expect("cross-market inference compatibility surface");
        assert!(compatibility.contains("pub use trading_core::"));
        assert!(!compatibility.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn cross_market_training_is_physically_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for module in [
        "cross_market_fusion.rs",
        "cross_market_fusion_training.rs",
        "poly_markov.rs",
    ] {
        assert!(
            root.join("crates/trading-research/src")
                .join(module)
                .is_file()
        );
        assert!(!root.join("src/research").join(module).exists(), "{module}");
    }
}

#[test]
fn microstructure_path_classification_and_shape_calibration_have_focused_owners() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let boundaries = [
        (
            "src/liquidity/microstructure.rs",
            [
                "src/liquidity/microstructure/persistence.rs",
                "crates/trading-core/src/shadow_queue.rs",
            ],
        ),
        (
            "crates/trading-core/src/crowd_entry_path_monte_carlo.rs",
            [
                "crates/trading-core/src/crowd_entry_path_monte_carlo_estimate.rs",
                "",
            ],
        ),
        (
            "crates/trading-research/src/ten_minute_path_risk/shape_calibration.rs",
            [
                "crates/trading-research/src/ten_minute_path_risk/shape_calibration/persistence.rs",
                "",
            ],
        ),
    ];

    for (owner, modules) in boundaries {
        let source = fs::read_to_string(root.join(owner))
            .unwrap_or_else(|error| panic!("read {owner}: {error}"));
        assert!(
            production_line_count(&source) < 800,
            "{owner} still owns {} production lines",
            production_line_count(&source)
        );
        for module in modules.into_iter().filter(|module| !module.is_empty()) {
            let module_source = fs::read_to_string(root.join(module))
                .unwrap_or_else(|error| panic!("read {module}: {error}"));
            assert!(
                production_line_count(&module_source) < 800,
                "{module} owns {} production lines",
                production_line_count(&module_source)
            );
        }
    }
}

#[test]
fn poly_two_leg_samples_and_m2_live_shadow_delegate_persistence_shapes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let boundaries = [
        (
            "crates/trading-runtime/src/app/poly_two_leg_samples.rs",
            "crates/trading-runtime/src/app/poly_two_leg_samples/fields.rs",
            "fn sample_fields(",
        ),
        (
            "crates/trading-research/src/ten_minute_m2/live_shadow.rs",
            "crates/trading-research/src/ten_minute_m2/live_shadow/persistence.rs",
            "fn append_terminal_events(",
        ),
    ];

    for (owner, module, delegated_helper) in boundaries {
        let owner_source = fs::read_to_string(root.join(owner))
            .unwrap_or_else(|error| panic!("read {owner}: {error}"));
        let module_source = fs::read_to_string(root.join(module))
            .unwrap_or_else(|error| panic!("read {module}: {error}"));
        assert!(owner_source.contains("mod "));
        assert!(!owner_source.contains(delegated_helper));
        assert!(module_source.contains(delegated_helper));
        assert!(production_line_count(&owner_source) < 800, "{owner}");
        assert!(production_line_count(&module_source) < 800, "{module}");
    }
}

#[test]
fn domain_modules_do_not_depend_on_app_owned_csv_storage() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    rust_sources(&project.join("src"), &mut sources);

    let offenders = sources
        .into_iter()
        .filter(|path| {
            let source = fs::read_to_string(path).expect("read Rust source");
            [
                "app::csv_writer",
                "storage::csv_writer",
                "super::csv_writer",
                "crate::storage::csv",
            ]
            .iter()
            .any(|forbidden| source.contains(forbidden))
        })
        .map(|path| {
            path.strip_prefix(project)
                .expect("project-relative source")
                .display()
                .to_string()
        })
        .collect::<Vec<_>>();

    assert!(
        offenders.is_empty(),
        "production modules still use root/app CSV compatibility routes: {}",
        offenders.join(", ")
    );
    assert!(
        !project.join("src/storage/csv_writer.rs").exists(),
        "root package must not own managed CSV implementation"
    );
    let infra = fs::read_to_string(project.join("crates/trading-infra/src/storage/managed_csv.rs"))
        .expect("infra managed CSV source");
    for owned in [
        "pub enum CsvHeaderPolicy",
        "pub fn append_csv_row(",
        "pub fn append_csv_rows(",
        "pub fn prepare_csv_header(",
        "pub fn initialize_csv(",
    ] {
        assert!(infra.contains(owned), "{owned}");
    }
    assert!(
        !project.join("src/storage/csv.rs").exists(),
        "root package must not re-export infra CSV parsing"
    );
    assert!(
        !project.join("src/storage/atomic_json.rs").exists(),
        "root package must not re-export infra atomic JSON"
    );
    let storage = fs::read_to_string(project.join("src/storage.rs")).expect("root storage source");
    assert!(!storage.contains("managed_csv as csv_writer"));
    assert!(!storage.contains("mod csv;"));
    assert!(!storage.contains("mod atomic_json;"));
}

#[test]
fn shared_oos_lifecycle_has_one_research_owner_and_infra_owns_raw_append() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lifecycle_path = root.join("crates/trading-research/src/oos_lifecycle.rs");
    let lifecycle = fs::read_to_string(&lifecycle_path).expect("shared OOS lifecycle source");
    assert!(lifecycle.contains("pub struct OosRuntimeLayout"));

    let mut sources = Vec::new();
    rust_sources(&root.join("src"), &mut sources);
    let duplicate_owners = sources
        .into_iter()
        .filter(|path| path != &lifecycle_path)
        .filter(|path| {
            fs::read_to_string(path)
                .expect("read production source")
                .contains("struct OosRuntimeLayout")
        })
        .collect::<Vec<_>>();
    assert!(
        duplicate_owners.is_empty(),
        "duplicate OOS runtime layout owner"
    );

    let infra = fs::read_to_string(root.join("crates/trading-infra/src/storage/managed_csv.rs"))
        .expect("infra managed CSV source");
    assert!(infra.contains("pub fn append_preformatted_rows("));
    assert!(!lifecycle.contains("OpenOptions"));
    assert_eq!(
        lifecycle.matches("fn persist_named_json<").count(),
        1,
        "OOS JSON persistence must have one policy-aware implementation"
    );
    assert!(lifecycle.contains("let result = if durable"));
    assert!(
        !lifecycle.contains("persist_named_json_buffered"),
        "buffered OOS persistence must not duplicate the durable implementation"
    );
}

#[test]
fn m3_future_oos_uses_shared_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lifecycle = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m2/calibration_v3/future_lifecycle.rs"),
    )
    .expect("M3 Future OOS lifecycle source");
    let support = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m2/calibration_v3/future_support.rs"),
    )
    .expect("M3 Future OOS support source");

    assert!(lifecycle.contains("OosRuntimeLayout"));
    assert!(support.contains("append_preformatted_rows"));
    for forbidden in ["fs::read_dir", "initialize_new", "serde_json::from_slice"] {
        assert!(
            !lifecycle.contains(forbidden),
            "M3 lifecycle owns {forbidden}"
        );
    }
    for forbidden in [
        "OpenOptions::new()",
        "BufWriter::new",
        "fn persist_future_state_and_report",
    ] {
        assert!(!support.contains(forbidden), "M3 support owns {forbidden}");
    }
}

#[test]
fn m4_future_oos_uses_shared_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-research/src/ten_minute_m4/future_oos.rs"))
            .expect("M4 Future OOS source");

    assert!(source.contains("OosRuntimeLayout"));
    assert!(source.contains("atomic_file::write_bytes"));
    for forbidden in [
        "fs::read_dir",
        "fn load_json<",
        "initialize_new",
        "with_extension(\"csv.pending\")",
        "fs::File::create",
        "writeln!(file",
    ] {
        assert!(
            !source.contains(forbidden),
            "M4 Future OOS owns {forbidden}"
        );
    }
}

#[test]
fn m2_future_oos_uses_shared_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-research/src/ten_minute_m2/future_oos.rs"))
            .expect("M2 Future OOS source");

    assert!(source.contains("OosRuntimeLayout"));
    assert!(source.contains("append_preformatted_rows"));
    assert!(source.contains("CsvDeliveryIndex"));
    assert!(source.contains("fn prepare_feature_ledger"));
    for forbidden in [
        "fs::read_dir(output_dir)",
        "serde_json::from_slice(&bytes)",
        "fn persist_state_and_report",
        "initialize_new",
        "OpenOptions::new()",
        "BufWriter::new",
        "fn load_feature_keys",
        "fn feature_key",
    ] {
        assert!(
            !source.contains(forbidden),
            "M2 Future OOS owns {forbidden}"
        );
    }
}

#[test]
fn lead5m_future_oos_uses_shared_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lifecycle = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m0_lead5m_oos/lifecycle.rs"),
    )
    .expect("Lead5m Future OOS lifecycle source");
    let persistence = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m0_lead5m_oos/persistence.rs"),
    )
    .expect("Lead5m Future OOS persistence source");

    assert!(lifecycle.contains("OosRuntimeLayout"));
    assert!(persistence.contains("append_preformatted_rows"));
    for forbidden in ["serde_json::from_slice", "write_pretty_durable"] {
        assert!(
            !lifecycle.contains(forbidden),
            "Lead5m lifecycle owns {forbidden}"
        );
    }
    for forbidden in [
        "OpenOptions::new()",
        "fn append_future_event",
        "serde_json::from_slice",
    ] {
        assert!(
            !persistence.contains(forbidden),
            "Lead5m persistence owns {forbidden}"
        );
    }
}

#[test]
fn path_risk_future_oos_uses_shared_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lifecycle = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_path_risk/future_oos/lifecycle.rs"),
    )
    .expect("Path Risk Future OOS lifecycle source");
    let persistence = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_path_risk/future_oos/persistence.rs"),
    )
    .expect("Path Risk Future OOS persistence source");

    assert!(lifecycle.contains("OosRuntimeLayout"));
    assert!(persistence.contains("append_preformatted_rows"));
    assert!(persistence.contains("CsvDeliveryIndex"));
    assert!(lifecycle.contains("RecoverablePidLock"));
    for forbidden in [
        "atomic_json::write_pretty(&output_dir",
        "OpenOptions::new()",
    ] {
        assert!(
            !lifecycle.contains(forbidden),
            "Path Risk lifecycle owns {forbidden}"
        );
        assert!(
            !persistence.contains(forbidden),
            "Path Risk persistence owns {forbidden}"
        );
    }
    assert!(!persistence.contains("fn load_json<"));
    assert!(!persistence.contains("fn existing_keys"));
    assert!(!persistence.contains("fn existing_coverage_keys"));
}

#[test]
fn workspace_has_a_network_free_trading_core_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = fs::read_to_string(root.join("Cargo.toml")).expect("workspace manifest");
    assert!(workspace.contains("crates/trading-core"));

    let core_manifest =
        fs::read_to_string(root.join("crates/trading-core/Cargo.toml")).expect("core manifest");
    for forbidden in ["reqwest", "rusqlite", "tokio", "axum", "tracing-subscriber"] {
        assert!(
            !core_manifest.contains(forbidden),
            "trading-core must not depend on {forbidden}"
        );
    }
}

#[test]
fn workspace_has_trading_infra_built_on_core_without_runtime_or_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = fs::read_to_string(root.join("Cargo.toml")).expect("workspace manifest");
    assert!(workspace.contains("crates/trading-infra"));

    let manifest =
        fs::read_to_string(root.join("crates/trading-infra/Cargo.toml")).expect("infra manifest");
    assert!(manifest.contains("trading-core"));
    assert!(!manifest.contains("trading-runtime"));
    assert!(!manifest.contains("trading-research"));
}

#[test]
fn websocket_transport_and_polymarket_protocol_are_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (owner, compatibility, forbidden) in [
        (
            "crates/trading-infra/src/websocket_transport.rs",
            "src/exchange/binance_transport.rs",
            "pub async fn connect_websocket(",
        ),
        (
            "crates/trading-infra/src/polymarket_ws.rs",
            "src/exchange/polymarket_ws.rs",
            "pub enum MarketEvent",
        ),
    ] {
        assert!(root.join(owner).is_file(), "{owner}");
        let compatibility = fs::read_to_string(root.join(compatibility))
            .expect("exchange infrastructure compatibility surface");
        assert!(compatibility.contains("pub use trading_infra::"));
        assert!(!compatibility.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn market_data_contracts_and_binance_websocket_are_owned_by_core_and_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-core/src/market_data.rs")
            .is_file()
    );
    let types = fs::read_to_string(root.join("crates/trading-runtime/src/types.rs"))
        .expect("runtime type compatibility");
    let facts = fs::read_to_string(root.join("crates/trading-core/src/feature_facts.rs"))
        .expect("core feature facts");
    assert!(types.contains("pub use trading_core::feature_facts::*;"));
    assert!(facts.contains("pub use crate::market_data::{Candle, FundingPoint, OiPoint};"));
    assert!(!types.contains("pub struct Candle"));

    assert!(
        root.join("crates/trading-infra/src/binance_ws.rs")
            .is_file()
    );
    let compatibility = fs::read_to_string(root.join("src/exchange/binance_ws.rs"))
        .expect("Binance websocket compatibility surface");
    assert!(compatibility.contains("pub use trading_infra::binance_ws::*;"));
    assert!(!compatibility.contains("pub struct AggTradeEvent"));
}

#[test]
fn binance_rest_depth_and_orderbook_are_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (owner, compatibility, forbidden) in [
        (
            "crates/trading-infra/src/orderbook.rs",
            "src/liquidity/orderbook.rs",
            "pub struct OrderBook",
        ),
        (
            "crates/trading-infra/src/binance_depth.rs",
            "src/exchange/binance_depth.rs",
            "pub fn parse_depth_snapshot(",
        ),
        (
            "crates/trading-infra/src/binance_rest.rs",
            "src/exchange/binance_rest.rs",
            "pub struct BinanceRestClient",
        ),
    ] {
        assert!(root.join(owner).is_file(), "{owner}");
        let compatibility = fs::read_to_string(root.join(compatibility))
            .expect("Binance infrastructure compatibility surface");
        assert!(compatibility.contains("pub use trading_infra::"));
        assert!(!compatibility.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn workspace_has_trading_research_built_on_core_and_infra_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = fs::read_to_string(root.join("Cargo.toml")).expect("workspace manifest");
    assert!(workspace.contains("crates/trading-research"));

    let manifest = fs::read_to_string(root.join("crates/trading-research/Cargo.toml"))
        .expect("research manifest");
    assert!(manifest.contains("trading-core"));
    assert!(manifest.contains("trading-infra"));
    assert!(!manifest.contains("trading-runtime"));
    assert!(!manifest.contains("trading_system"));
    for implementation_dependency in ["anyhow", "chrono", "serde", "serde_json"] {
        assert!(
            manifest
                .lines()
                .any(|line| line.trim_start().starts_with(implementation_dependency)),
            "physical research owner must declare {implementation_dependency}"
        );
    }
}

#[test]
fn workspace_runtime_depends_on_core_and_infra_but_not_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = fs::read_to_string(root.join("Cargo.toml")).expect("workspace manifest");
    assert!(workspace.contains("crates/trading-runtime"));

    let manifest = fs::read_to_string(root.join("crates/trading-runtime/Cargo.toml"))
        .expect("runtime manifest");
    assert!(manifest.contains("trading-core"));
    assert!(manifest.contains("trading-infra"));
    assert!(!manifest.contains("trading-research"));
}

#[test]
fn root_package_exposes_dedicated_research_binary_without_changing_default_run() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("workspace manifest");
    assert!(manifest.contains("default-run = \"trading_system\""));
    assert!(root.join("src/bin/trading_research.rs").is_file());
}

#[test]
fn root_research_dependency_is_transitional_and_runtime_stays_research_free() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("root manifest");
    assert!(
        manifest.lines().any(|line| {
            line.trim_start().starts_with("trading-research")
                && line.contains("path = \"crates/trading-research\"")
        }),
        "root command compatibility must route migrated research commands to their physical owner"
    );
    let runtime = fs::read_to_string(root.join("crates/trading-runtime/Cargo.toml"))
        .expect("runtime manifest");
    assert!(!runtime.contains("trading-research"));
}

#[test]
fn fully_defaultable_configs_have_one_default_value_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/config/settlement.rs",
        "crates/trading-runtime/src/config/polymarket.rs",
    ] {
        let source = fs::read_to_string(root.join(relative))
            .unwrap_or_else(|error| panic!("read {relative}: {error}"));
        assert!(
            !source.contains("#[serde(default = \"default_"),
            "{relative} still duplicates defaults between serde field hooks and Default"
        );
    }
}

#[test]
fn research_runtime_configs_do_not_duplicate_named_serde_defaults() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = fs::read_to_string(root.join("crates/trading-runtime/src/config/research.rs"))
        .expect("research configuration source");

    for duplicated_hook in [
        "#[serde(default = \"default_microstructure_samples_",
        "#[serde(default = \"default_microstructure_sample_",
        "#[serde(default = \"default_microstructure_markout_",
        "#[serde(default = \"default_depth_",
        "#[serde(default = \"default_pending_markout_",
        "#[serde(default = \"default_max_markout_lag_ms",
        "#[serde(default = \"default_ten_minute_pricing_",
        "#[serde(default = \"default_ten_minute_m0_",
        "#[serde(default = \"default_poly_two_leg_",
        "#[serde(default = \"default_poly_markov_",
        "#[serde(default = \"default_cross_market_fusion_",
        "#[serde(default = \"default_true",
        "#[serde(default = \"default_ten_minute_candidate_",
        "#[serde(default = \"default_microstructure_freeze_",
    ] {
        assert!(
            !source.contains(duplicated_hook),
            "research.rs still carries duplicated serde hook {duplicated_hook}"
        );
    }
}

#[test]
fn ten_minute_command_family_is_not_owned_by_the_top_level_dispatcher() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/dispatch.rs"))
        .expect("top-level command dispatcher");
    let ten_minute =
        fs::read_to_string(root.join("crates/trading-research/src/command_dispatch/ten_minute.rs"))
            .expect("ten-minute command dispatcher");

    assert!(dispatcher.contains("command_dispatch::dispatch_m2(command)?"));
    assert!(dispatcher.contains("command_dispatch::dispatch_m4(command)?"));
    assert!(dispatcher.contains("command_dispatch::dispatch_path_risk(command)?"));
    assert!(!dispatcher.contains("fn dispatch_ten_minute_m2"));
    assert!(!dispatcher.contains("fn dispatch_ten_minute_m4"));
    assert!(!dispatcher.contains("fn dispatch_ten_minute_path_risk"));
    for (module, dispatcher_fn) in [
        ("m2", "pub fn dispatch_m2"),
        ("m4", "pub fn dispatch_m4"),
        ("path_risk", "pub fn dispatch_path_risk"),
    ] {
        let source = fs::read_to_string(root.join(format!(
            "crates/trading-research/src/command_dispatch/ten_minute/{module}.rs"
        )))
        .unwrap_or_else(|error| panic!("ten-minute {module} dispatcher: {error}"));
        assert!(ten_minute.contains(&format!("mod {module};")), "{module}");
        assert!(
            ten_minute.contains(&format!("pub use {module}::*;")),
            "{module} compatibility route"
        );
        assert!(source.contains(dispatcher_fn), "{dispatcher_fn}");
        assert!(!ten_minute.contains(dispatcher_fn));
        assert!(source.lines().count() < 800, "{module}");
    }
    assert!(ten_minute.lines().count() < 800);
    assert!(
        dispatcher.lines().count() < 3_000,
        "top-level dispatcher must stay below 3,000 lines after ownership extraction"
    );
}

#[test]
fn crowd_entry_joint_path_commands_are_owned_by_their_command_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/dispatch.rs"))
        .expect("top-level command dispatcher");
    let joint_path = fs::read_to_string(
        root.join("crates/trading-research/src/command_dispatch/crowd_entry_joint_path.rs"),
    )
    .expect("Crowd Entry joint-path command module");

    assert!(dispatcher.contains("command_dispatch::build_joint_path("));
    assert!(dispatcher.contains("command_dispatch::validate_joint_path(&artifact)?"));
    for retired_owner in [
        "fn build_crowd_entry_joint_path",
        "fn validate_crowd_entry_joint_path_artifact",
        "fn load_v5_comparison_samples",
    ] {
        assert!(!dispatcher.contains(retired_owner), "{retired_owner}");
    }
    assert!(joint_path.contains("pub fn build("));
    assert!(joint_path.contains("pub fn validate("));
}

#[test]
fn offline_archive_and_settlement_maintenance_are_owned_by_operations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/runtime_router.rs"))
        .expect("runtime command dispatcher");
    let research_dispatcher =
        fs::read_to_string(root.join("src/main/dispatch.rs")).expect("research command dispatcher");
    let operations = fs::read_to_string(root.join("src/main/dispatch/operations.rs"))
        .expect("operations command module");

    assert!(dispatcher.contains("mod operations;"));
    assert!(dispatcher.contains("operations::dispatch_archive(command)?"));
    assert!(dispatcher.contains("operations::settlement_trace("));
    assert!(dispatcher.contains("operations::settlement_check("));
    assert!(dispatcher.contains("operations::settlement_maintain("));
    assert!(!research_dispatcher.contains("mod operations;"));
    for implementation in [
        "archive::archive_generation",
        "SettlementMaintenance::open",
        "cleanup_acknowledged_before",
    ] {
        assert!(!dispatcher.contains(implementation), "{implementation}");
        assert!(operations.contains(implementation), "{implementation}");
    }
}

#[test]
fn command_and_archive_writes_use_trading_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-infra/src/archive/manifest.rs",
        "crates/trading-research/src/command_dispatch/crowd_entry_joint_path.rs",
        "crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("persistence caller source");
        for retired in [
            "fn write_json_atomic",
            "fn write_text_atomic",
            "fn write_bytes_atomic",
            "fn write_joint_path_json_atomic",
            "fn write_path_risk_json_atomic",
        ] {
            assert!(!source.contains(retired), "{relative}: {retired}");
        }
    }
    let archive = fs::read_to_string(root.join("crates/trading-runtime/src/archive/mod.rs"))
        .expect("archive source");
    assert!(archive.contains("trading_infra::storage"));
}

#[test]
fn archive_support_is_physically_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-infra/src/archive/mod.rs"))
        .expect("Infra Archive support owner");
    for module in ["bundle", "manifest", "safety", "transaction"] {
        assert!(owner.contains(&format!("mod {module};")));
        assert!(!root.join(format!("src/archive/{module}.rs")).exists());
    }
    let runtime = fs::read_to_string(root.join("crates/trading-runtime/src/archive/mod.rs"))
        .expect("Runtime Archive orchestration owner");
    assert!(runtime.contains("trading_infra::archive"));
    assert!(runtime.contains("mod inventory;"));
    let facade = fs::read_to_string(root.join("src/archive/mod.rs"))
        .expect("root Archive compatibility facade");
    assert_eq!(facade.trim(), "pub use trading_runtime::archive::*;");
    assert!(!facade.contains("mod bundle;"));
    assert!(!facade.contains("mod manifest;"));
    assert!(!facade.contains("mod safety;"));
    assert!(!facade.contains("mod transaction;"));
}

#[test]
fn path_risk_directory_artifacts_use_shared_publish_transaction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-infra/src/storage/directory_publish.rs")
            .exists()
    );
    for relative in [
        "crates/trading-research/src/ten_minute_path_risk/l2_sweep.rs",
        "crates/trading-research/src/ten_minute_path_risk/shape_calibration/persistence.rs",
        "crates/trading-research/src/ten_minute_path_risk/structural_sweep.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Path Risk persistence owner");
        assert!(source.contains("publish_new_directory"), "{relative}");
        assert!(!source.contains("fs::rename(&temporary"), "{relative}");
        assert!(
            !source.contains("fs::remove_dir_all(&temporary"),
            "{relative}"
        );
    }
}

#[test]
fn m0_dataset_artifacts_use_shared_idempotent_publish_transaction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/ten_minute_m0_dataset/artifacts.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M0 dataset artifact owner");
        assert!(
            source.contains("publish_idempotent_directory"),
            "{relative}"
        );
        assert!(source.contains("unique_staging_path"), "{relative}");
        assert!(source.contains("valid_artifact_id"), "{relative}");
        assert!(!source.contains("fn directories_match"), "{relative}");
        assert!(!source.contains("fn valid_dataset_id"), "{relative}");
        assert!(
            !source.contains("result.is_err() && staging.exists()"),
            "{relative}"
        );
    }
}

#[test]
fn dynamic_gaussian_elimination_is_owned_by_research_numerics() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let numerics = fs::read_to_string(root.join("crates/trading-research/src/numerics.rs"))
        .expect("shared research numerics owner");
    assert!(numerics.contains("solve_dense_linear_system"));
    for relative in [
        "crates/trading-research/src/ten_minute_m2/training.rs",
        "crates/trading-research/src/ten_minute_m4/dual_head_model.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("logistic training owner");
        assert!(source.contains("solve_dense_linear_system"), "{relative}");
        assert!(!source.contains("fn solve_linear_system"), "{relative}");
    }
}

#[test]
fn remaining_runtime_and_research_json_state_uses_shared_atomic_infrastructure() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/daily_report.rs",
        "crates/trading-runtime/src/liquidity_wall_state.rs",
        "crates/trading-research/src/command_dispatch/microstructure_reports.rs",
        "crates/trading-research/src/microstructure_freeze.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("JSON persistence caller");
        let source = source
            .split("#[cfg(test)]")
            .next()
            .expect("production source");
        assert!(source.contains("atomic_json"), "{relative}");
        assert!(!source.contains("fs::write(path"), "{relative}");
        assert!(!source.contains("std::fs::write("), "{relative}");
        assert!(!source.contains("fn persist_json_atomic"), "{relative}");
    }
}

#[test]
fn m0_research_commands_are_owned_by_one_command_family() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/dispatch.rs"))
        .expect("top-level command dispatcher");
    let m0 = fs::read_to_string(root.join("src/main/dispatch/m0.rs")).expect("M0 command module");

    assert!(dispatcher.contains("mod m0;"));
    for variant in [
        "Command::TenMinuteM0Train",
        "Command::TenMinuteM0BuildDataset",
        "Command::TenMinuteM0BuildLead5mDataset",
        "Command::TenMinuteM0Lead5mOos",
    ] {
        assert!(m0.contains(variant), "{variant}");
    }
    assert!(dispatcher.contains("m0::dispatch(command).await?"));
    assert!(!dispatcher.contains("train_m0_models_with_eligible_internal_features"));
    assert!(!dispatcher.contains("write_m0_dataset_artifacts"));
    assert!(!dispatcher.contains("initialize_lead5m_future_oos"));
    assert!(m0.contains("pub(super) async fn dispatch(command: Command)"));
    let lead5m =
        fs::read_to_string(root.join("crates/trading-research/src/command_dispatch/m0_lead5m.rs"))
            .expect("Research-owned Lead5m command execution");
    assert!(lead5m.contains("pub fn build_dataset("));
    assert!(lead5m.contains("pub async fn dispatch_oos("));
    assert!(!m0.contains("build_lead5m_dataset("));
    assert!(!m0.contains("initialize_lead5m_future_oos("));
    assert!(!m0.contains("update_lead5m_future_oos("));
    let dataset =
        fs::read_to_string(root.join("crates/trading-research/src/command_dispatch/m0_dataset.rs"))
            .expect("Research-owned M0 dataset command execution");
    assert!(dataset.contains("pub fn build_dataset("));
    assert!(!m0.contains("load_core_sqlite_snapshot("));
    assert!(!m0.contains("write_m0_dataset_artifacts("));
    let training =
        fs::read_to_string(root.join("crates/trading-research/src/command_dispatch/m0_train.rs"))
            .expect("Research-owned M0 training execution");
    assert!(training.contains("pub fn train("));
    assert!(!m0.contains("train_m0_models_with_eligible_internal_features("));
    assert!(!m0.contains("evaluate_m0_future_oos("));
    assert!(!m0.contains("persist_m0_model_atomic("));
}

#[test]
fn ten_minute_and_cross_market_reports_are_owned_by_research_dispatch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/dispatch.rs"))
        .expect("top-level command dispatcher");
    let reports = fs::read_to_string(root.join("src/main/dispatch/research_reports.rs"))
        .expect("research report command module");
    let execution =
        fs::read_to_string(root.join("crates/trading-research/src/command_dispatch/reports.rs"))
            .expect("Research-owned report execution");

    assert!(dispatcher.contains("mod research_reports;"));
    for variant in [
        "Command::CrossMarketProbabilityReport",
        "Command::TenMinutePricingReport",
        "Command::PolyTwoLegReport",
        "Command::CrossMarketFusionUpdate",
        "Command::TenMinuteCandidateUpdate",
    ] {
        assert!(reports.contains(variant), "{variant}");
    }
    assert!(dispatcher.contains("research_reports::dispatch(command)?"));
    assert!(!dispatcher.contains("build_ten_minute_pricing_report"));
    assert!(!reports.contains("build_ten_minute_pricing_report"));
    assert!(!reports.contains("cross_market_probability::build_report"));
    assert!(reports.contains("run_poly_two_leg_report("));
    assert!(execution.contains("pub fn run_ten_minute_pricing_report"));
    assert!(execution.contains("pub fn run_poly_two_leg_report"));
    assert!(execution.contains("pub fn run_cross_market_probability_report"));
    assert!(!dispatcher.contains("apply_fusion_window"));
    assert!(!dispatcher.contains("apply_candidate_window"));
    assert!(reports.contains("pub(super) fn dispatch(command: Command)"));
}

#[test]
fn realtime_service_commands_are_owned_by_runtime_dispatch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/runtime_router.rs"))
        .expect("runtime command dispatcher");
    let research_dispatcher =
        fs::read_to_string(root.join("src/main/dispatch.rs")).expect("research command dispatcher");
    let runtime = fs::read_to_string(root.join("src/main/dispatch/runtime.rs"))
        .expect("runtime command module");

    assert!(dispatcher.contains("mod runtime_dispatch;"));
    for variant in [
        "Command::CrowdEntryForecast",
        "Command::Run",
        "Command::Liquidity",
        "Command::LiquidityServe",
        "Command::PolymarketProbability",
        "Command::TenMinuteM0Probability",
    ] {
        assert!(runtime.contains(variant), "{variant}");
    }
    assert!(dispatcher.contains("runtime_dispatch::dispatch(command).await?"));
    assert!(!research_dispatcher.contains("mod runtime_dispatch;"));
    assert!(!dispatcher.contains("watch_liquidity_json_stream"));
    assert!(!dispatcher.contains("run_polymarket_probability_collector"));
    assert!(runtime.contains("pub(super) async fn dispatch(command: Command)"));
}

#[test]
fn default_binary_compiles_only_runtime_and_operations_dispatch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let main = fs::read_to_string(root.join("src/main.rs")).expect("default binary owner");
    let router = root.join("src/main/runtime_router.rs");

    assert!(router.is_file(), "default binary needs a dedicated router");
    assert!(
        main.contains("#[path = \"main/runtime_router.rs\"]\nmod dispatch;"),
        "default binary must not compile the full research dispatcher"
    );
    assert!(
        !main.contains("#[path = \"main/dispatch.rs\"]\nmod dispatch;"),
        "full research dispatcher belongs only to trading_research"
    );
}

#[test]
fn default_binary_uses_a_runtime_only_cli_surface() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let main = fs::read_to_string(root.join("src/main.rs")).expect("default binary source");
    let runtime_cli =
        fs::read_to_string(root.join("src/main/runtime_cli.rs")).expect("runtime-only CLI owner");

    assert!(main.contains("#[path = \"main/runtime_cli.rs\"]"));
    for runtime_command in [
        "CrowdEntryForecast",
        "Run",
        "Liquidity",
        "LiquidityServe",
        "PolymarketProbability",
        "TenMinuteM0Probability",
        "SettlementTrace",
        "SettlementCheck",
        "SettlementMaintain",
    ] {
        assert!(runtime_cli.contains(runtime_command), "{runtime_command}");
    }
    for research_command in [
        "TenMinuteM2",
        "TenMinuteM4",
        "TenMinutePathRisk",
        "Backtest",
        "Optimize",
        "MicrostructureEdge",
    ] {
        assert!(
            !runtime_cli.contains(research_command),
            "default binary must not compile research CLI variant {research_command}"
        );
    }
}

#[test]
fn root_research_library_facades_are_retired_from_all_builds() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("root manifest");
    let library = fs::read_to_string(root.join("src/lib.rs")).expect("root library");

    assert!(
        manifest.contains("research-cli = [\"dep:trading-research\"]"),
        "research compatibility needs an explicit opt-in feature"
    );
    assert!(
        manifest.contains("required-features = [\"research-cli\"]"),
        "the research binary must be the only feature-gated owner"
    );
    assert!(
        manifest
            .contains("trading-research = { path = \"crates/trading-research\", optional = true }"),
        "runtime builds must not have a mandatory research dependency"
    );
    assert!(!library.contains("pub mod research;"));
    assert!(!root.join("src/research/mod.rs").exists());
}

#[test]
fn model_neutral_strategy_risk_metrics_are_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/trading-core/src/strategy_risk.rs"))
        .expect("core strategy-risk owner");
    let runtime = fs::read_to_string(root.join("crates/trading-runtime/src/risk_report.rs"))
        .expect("runtime risk-report compatibility owner");

    for symbol in [
        "pub struct StrategyOutcome",
        "pub struct StrategyRiskMetrics",
        "pub fn calculate_strategy_risk_metrics",
    ] {
        assert!(core.contains(symbol), "{symbol}");
        assert!(!runtime.contains(symbol), "{symbol}");
    }
    assert!(!runtime.contains("strategy_risk"));
}

#[test]
fn governance_and_operations_reports_follow_core_research_boundaries() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/trading-core/src/governance.rs"))
        .expect("core governance owner");
    let research_lib = fs::read_to_string(root.join("crates/trading-research/src/lib.rs"))
        .expect("research library owner");
    let root_lib = fs::read_to_string(root.join("src/lib.rs")).expect("root compatibility library");

    assert!(core.contains("pub fn assess_rule_governance"));
    assert!(!core.contains("AlphaConfig"));
    assert!(research_lib.contains("pub mod ops_report;"));
    assert!(research_lib.contains("pub mod daily_report;"));
    assert!(!root_lib.contains("pub mod governance;"));
    assert!(!root_lib.contains("pub mod ops_report;"));
    assert!(!root_lib.contains("pub mod daily_report;"));
}

#[test]
fn risk_reporting_is_research_owned_while_live_loss_classification_stays_runtime_owned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let research = fs::read_to_string(root.join("crates/trading-research/src/risk_report.rs"))
        .expect("research risk-report owner");
    let runtime = fs::read_to_string(root.join("crates/trading-runtime/src/risk_report.rs"))
        .expect("runtime paper-loss classifier");
    let root_lib = fs::read_to_string(root.join("src/lib.rs")).expect("root library");

    assert!(research.contains("pub fn load_paper_outcomes_from_csv"));
    assert!(research.contains("pub fn format_strategy_risk_report"));
    assert!(!research.contains("pub fn classify_paper_loss"));
    assert!(runtime.contains("pub fn classify_paper_loss"));
    assert!(!runtime.contains("pub fn load_paper_outcomes_from_csv"));
    assert!(!root_lib.contains("pub mod risk_report;"));
}

#[test]
fn backtest_result_protocol_is_core_owned_for_research_consumers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let protocol = fs::read_to_string(root.join("crates/trading-core/src/backtest_protocol.rs"))
        .expect("core backtest protocol owner");
    let backtest = fs::read_to_string(root.join("crates/trading-runtime/src/backtest.rs"))
        .expect("backtest producer");
    let research_lib = fs::read_to_string(root.join("crates/trading-research/src/lib.rs"))
        .expect("research library");
    let root_lib = fs::read_to_string(root.join("src/lib.rs")).expect("root library");

    for symbol in [
        "pub enum BacktestEntryMode",
        "pub struct BacktestReport",
        "pub struct BacktestSignalResult",
        "pub struct BacktestOutcome",
    ] {
        assert!(protocol.contains(symbol), "{symbol}");
        assert!(!backtest.contains(symbol), "{symbol}");
    }
    assert!(backtest.contains("pub use trading_core::backtest_protocol::"));
    assert!(research_lib.contains("pub mod optimization;"));
    assert!(research_lib.contains("pub mod ruleset;"));
    assert!(!root_lib.contains("pub mod optimization;"));
    assert!(!root_lib.contains("pub mod ruleset;"));
}

#[test]
fn model_neutral_feature_facts_are_core_owned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/trading-core/src/feature_facts.rs"))
        .expect("core feature facts owner");
    let runtime = fs::read_to_string(root.join("crates/trading-runtime/src/types.rs"))
        .expect("runtime decision types owner");

    for symbol in [
        "pub struct FeatureSnapshot",
        "pub struct LiveWindowState",
        "pub enum DataHealth",
        "pub enum MarketRegime",
    ] {
        assert!(core.contains(symbol), "{symbol}");
        assert!(!runtime.contains(symbol), "{symbol}");
    }
    assert!(runtime.contains("pub use trading_core::feature_facts::*;"));
    assert!(runtime.contains("pub struct MarketDecision"));
    assert!(runtime.contains("pub struct LiquidityReadinessDiagnostics"));
}

#[test]
fn deterministic_feature_calculations_are_core_owned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for module in [
        "indicators",
        "wave",
        "staircase",
        "trend",
        "dynamic_structure",
        "regime",
    ] {
        assert!(
            root.join(format!("crates/trading-core/src/features/{module}.rs"))
                .is_file(),
            "core feature owner missing for {module}"
        );
        let facade = fs::read_to_string(
            root.join(format!("crates/trading-runtime/src/features/{module}.rs")),
        )
        .unwrap_or_else(|error| panic!("runtime feature facade missing for {module}: {error}"));
        assert_eq!(
            facade.trim(),
            format!("pub use trading_core::features::{module}::*;"),
            "runtime feature facade must remain compatibility-only for {module}"
        );
    }
}

#[test]
fn research_cli_dispatch_uses_true_crate_owners_instead_of_root_facades() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/command_cli.rs",
        "src/main/dispatch/governance.rs",
        "src/main/dispatch/m0.rs",
        "src/main/dispatch/research_reports.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("research CLI source");
        assert!(!source.contains("trading_system::"), "{relative}");
    }
    let dispatcher =
        fs::read_to_string(root.join("src/main/dispatch.rs")).expect("research dispatcher source");
    assert!(!dispatcher.contains("trading_system::"));
    let backtest_adapter = fs::read_to_string(root.join("src/main/dispatch/backtest.rs"))
        .expect("root Backtest command adapter");
    assert!(backtest_adapter.contains("use trading_runtime::backtest"));
    assert!(backtest_adapter.contains("Command::Backtest"));
    assert!(backtest_adapter.contains("Command::Optimize"));
    assert!(backtest_adapter.contains("Command::Ruleset"));
    let governance = fs::read_to_string(root.join("src/main/dispatch/governance.rs"))
        .expect("governance dispatcher");
    assert!(!governance.contains("backtest::"));
}

#[test]
fn research_cli_definitions_are_physically_owned_by_research_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-research/src/command_cli.rs");
    assert!(owner.is_file(), "research CLI owner is missing");
    assert!(
        !root.join("src/main/cli.rs").exists(),
        "Root must not retain the full research CLI definition"
    );
    let research_lib = fs::read_to_string(root.join("crates/trading-research/src/lib.rs"))
        .expect("research library");
    assert!(research_lib.contains("pub mod command_cli;"));
    let binary =
        fs::read_to_string(root.join("src/bin/trading_research.rs")).expect("research binary");
    assert!(binary.contains("trading_research::command_cli::Cli"));
    assert!(!binary.contains("../main/cli.rs"));
}

#[test]
fn m0_runtime_monitor_is_owned_by_runtime_without_research_dependency() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime_dispatch = fs::read_to_string(root.join("src/main/dispatch/runtime.rs"))
        .expect("runtime command dispatcher");
    let runtime_owner = root.join("crates/trading-runtime/src/ten_minute_m0_monitor.rs");
    let research_cli =
        fs::read_to_string(root.join("crates/trading-research/src/ten_minute_m0_cli.rs"))
            .expect("M0 research CLI owner");

    assert!(
        runtime_owner.is_file(),
        "M0 runtime monitor must live in runtime"
    );
    assert!(
        !runtime_dispatch.contains("trading_research"),
        "runtime commands must not call research implementations"
    );
    assert!(
        !research_cli.contains("run_ten_minute_m0_probability_monitor"),
        "research CLI must not own the live monitor lifecycle"
    );
}

#[test]
fn backtest_and_governance_commands_have_separate_owners() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/dispatch.rs"))
        .expect("top-level command dispatcher");
    let governance = fs::read_to_string(root.join("src/main/dispatch/governance.rs"))
        .expect("governance command module");
    let backtest = fs::read_to_string(root.join("src/main/dispatch/backtest.rs"))
        .expect("Backtest command adapter");

    assert!(dispatcher.contains("mod governance_dispatch;"));
    assert!(dispatcher.contains("mod backtest_dispatch;"));
    for variant in ["Command::Backtest", "Command::Optimize", "Command::Ruleset"] {
        assert!(backtest.contains(variant), "{variant}");
        assert!(!governance.contains(variant), "{variant}");
    }
    for variant in [
        "Command::RiskReport",
        "Command::Governance",
        "Command::Slo",
        "Command::Replay",
        "Command::OpsReport",
        "Command::DailyReport",
    ] {
        assert!(governance.contains(variant), "{variant}");
    }
    assert!(dispatcher.contains("backtest_dispatch::dispatch(command).await?"));
    assert!(dispatcher.contains("governance_dispatch::dispatch(command).await?"));
    assert!(!dispatcher.contains("run_recent_binance_backtest_with_entry_mode"));
    assert!(!dispatcher.contains("build_ops_report"));
    assert!(!dispatcher.contains("format_daily_report"));
    assert!(governance.contains("pub(super) async fn dispatch(command: Command)"));
    let runtime_owner = fs::read_to_string(root.join("crates/trading-runtime/src/backtest.rs"))
        .expect("Runtime Backtest owner");
    let facade = fs::read_to_string(root.join("src/backtest.rs")).expect("Backtest facade");
    assert!(runtime_owner.contains("pub async fn run_recent_binance_backtest"));
    assert_eq!(facade.trim(), "pub use trading_runtime::backtest::*;");
    assert!(backtest.contains("use trading_runtime::backtest"));
    assert!(!backtest.contains("use trading_system::backtest"));
}

#[test]
fn microstructure_research_commands_are_owned_by_microstructure_dispatch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dispatcher = fs::read_to_string(root.join("src/main/dispatch.rs"))
        .expect("top-level command dispatcher");
    let microstructure = fs::read_to_string(root.join("src/main/dispatch/microstructure.rs"))
        .expect("microstructure command module");

    assert!(dispatcher.contains("mod microstructure_dispatch;"));
    for variant in [
        "Command::MicrostructureEdge",
        "Command::MicrostructureAsofReversal",
        "Command::MicrostructureFreezeUpdate",
        "Command::AlphaContextEdge",
    ] {
        assert!(microstructure.contains(variant), "{variant}");
    }
    assert!(dispatcher.contains("microstructure_dispatch::dispatch(command)?"));
    assert!(!dispatcher.contains("build_microstructure_edge_report"));
    assert!(!dispatcher.contains("update_microstructure_freeze_state"));
    assert!(!dispatcher.contains("build_alpha_context_edge_report"));
    assert!(microstructure.contains("pub(super) fn dispatch(command: Command)"));
    let reports = fs::read_to_string(
        root.join("crates/trading-research/src/command_dispatch/microstructure_reports.rs"),
    )
    .expect("Research-owned microstructure report execution");
    assert!(reports.contains("pub fn run_asof_reversal("));
    assert!(reports.contains("pub fn run_alpha_context_edge("));
    assert!(reports.contains("pub fn run_edge("));
    assert!(reports.contains("pub fn run_freeze_update("));
    assert!(!microstructure.contains("build_out_of_sample_edge_report("));
    assert!(!microstructure.contains("build_forward_window_edge_report("));
    assert!(!microstructure.contains("build_asof_reversal_report("));
    assert!(!microstructure.contains("build_alpha_context_edge_report("));
    assert!(!microstructure.contains("apply_freeze_window("));
    assert!(!microstructure.contains("persist_freeze_state_atomic("));
}

#[test]
fn crowd_entry_runtime_delegates_path_and_probability_persistence_helpers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime =
        fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/runtime.rs"))
            .expect("Crowd Entry runtime source");
    let path_support = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/runtime/path_support.rs"),
    )
    .expect("Crowd Entry path support module");
    let probability_persistence = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/runtime/probability_persistence.rs"),
    )
    .expect("Crowd Entry probability persistence module");

    assert!(runtime.contains("mod path_support;"));
    assert!(runtime.contains("mod probability_persistence;"));
    assert!(runtime.contains("use path_support::*;"));
    assert!(runtime.contains("use probability_persistence::*;"));
    for helper in [
        "fn monte_carlo_heartbeat_display",
        "fn feature_observations",
        "fn probability_runtime_config",
    ] {
        assert!(path_support.contains(helper), "{helper}");
        assert!(!runtime.contains(helper), "{helper} remains in runtime.rs");
    }
    for helper in [
        "fn calibration_samples",
        "fn record_acknowledged_probability_settlement",
        "fn record_probability_runtime_update",
    ] {
        assert!(probability_persistence.contains(helper), "{helper}");
        assert!(!runtime.contains(helper), "{helper} remains in runtime.rs");
    }
    assert!(path_support.lines().count() < 800);
    assert!(probability_persistence.lines().count() < 800);
}

#[test]
fn crowd_entry_runtime_delegates_snapshot_and_joint_path_processing() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime =
        fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/runtime.rs"))
            .expect("Crowd Entry runtime source");
    let snapshot = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/runtime/snapshot_processing.rs"),
    )
    .expect("Crowd Entry snapshot processing module");
    let joint_path = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/runtime/joint_path_processing.rs"),
    )
    .expect("Crowd Entry joint-path processing module");

    assert!(runtime.contains("mod snapshot_processing;"));
    assert!(runtime.contains("mod joint_path_processing;"));
    assert!(snapshot.contains("fn process_snapshot("));
    assert!(joint_path.contains("fn evaluate_joint_path_frame("));
    for helper in ["fn process_snapshot(", "fn evaluate_joint_path_frame("] {
        assert!(!runtime.contains(helper), "{helper} remains in runtime.rs");
    }
    assert!(snapshot.lines().count() < 800);
    assert!(joint_path.lines().count() < 800);
}

#[test]
fn crowd_entry_runtime_delegates_market_event_ingestion() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime =
        fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/runtime.rs"))
            .expect("Crowd Entry runtime source");
    let ingestion = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/runtime/event_ingestion.rs"),
    )
    .expect("Crowd Entry event ingestion module");

    assert!(runtime.contains("mod event_ingestion;"));
    for helper in [
        "fn replace_latest_event",
        "fn spawn_event_forwarder",
        "fn process_event(",
        "fn update_open_interest_history",
    ] {
        assert!(ingestion.contains(helper), "{helper}");
        assert!(!runtime.contains(helper), "{helper} remains in runtime.rs");
    }
    let production_owner = runtime
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("Crowd Entry production owner");
    assert!(production_owner.lines().count() < 800);
    assert!(ingestion.lines().count() < 800);
}

#[test]
fn crowd_entry_legacy_resolution_is_test_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let settlement =
        fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/settlement.rs"))
            .expect("Crowd Entry settlement source");
    assert!(
        settlement.contains("#[cfg(test)]\nmod legacy_resolution;"),
        "legacy Crowd Entry resolution must be test-only"
    );
    assert!(
        settlement.contains("#[cfg(test)]\npub use legacy_resolution::tests::*;"),
        "legacy Crowd Entry exports must be test-only"
    );
}

#[test]
fn crowd_entry_settlement_delegates_resolution_and_task_construction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let settlement =
        fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/settlement.rs"))
            .expect("Crowd Entry settlement source");
    let resolution = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/settlement/resolution.rs"),
    )
    .expect("Crowd Entry settlement resolution module");
    let task_drafts = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/settlement/task_drafts.rs"),
    )
    .expect("Crowd Entry settlement task-draft module");
    let legacy = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/settlement/legacy_resolution.rs"),
    )
    .expect("Crowd Entry legacy settlement resolution module");

    for module in ["resolution", "task_drafts"] {
        assert!(settlement.contains(&format!("mod {module};")), "{module}");
        assert!(
            settlement.contains(&format!("pub use {module}::*;")),
            "{module} public compatibility surface"
        );
    }
    assert!(settlement.contains("#[cfg(test)]\nmod legacy_resolution;"));
    assert!(settlement.contains("#[cfg(test)]\npub use legacy_resolution::tests::*;"));
    for helper in [
        "fn resolve_crowd_entry_monte_carlo_payload(",
        "fn resolve_crowd_entry_joint_path_payload(",
        "fn validate_signal_relative_payload(",
    ] {
        assert!(resolution.contains(helper), "{helper}");
        assert!(
            !settlement.contains(helper),
            "{helper} remains in settlement.rs"
        );
    }
    for helper in ["fn monte_carlo_task_draft(", "fn joint_path_task_draft("] {
        assert!(task_drafts.contains(helper), "{helper}");
        assert!(
            !settlement.contains(helper),
            "{helper} remains in settlement.rs"
        );
    }
    for helper in [
        "fn resolve_crowd_entry_payload(",
        "fn resolve_crowd_entry_contract_payload(",
        "fn directional_event_outcome(",
    ] {
        assert!(legacy.contains(helper), "{helper}");
        assert!(
            !settlement.contains(helper),
            "{helper} remains in settlement.rs"
        );
    }
    assert!(resolution.lines().count() < 800);
    assert!(task_drafts.lines().count() < 800);
    assert!(legacy.lines().count() < 800);
}

#[test]
fn crowd_entry_settlement_retires_legacy_runtimes_and_delegates_delivery() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let settlement =
        fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/settlement.rs"))
            .expect("Crowd Entry settlement source");
    let monte_carlo = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/settlement/monte_carlo_runtime.rs"),
    )
    .expect("Crowd Entry Monte Carlo settlement runtime");
    let delivery = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/settlement/delivery.rs"),
    )
    .expect("Crowd Entry settlement delivery helpers");

    for module in ["monte_carlo_runtime", "delivery"] {
        assert!(settlement.contains(&format!("mod {module};")), "{module}");
    }
    assert!(settlement.contains("pub use monte_carlo_runtime::*;"));
    assert!(!settlement.contains("mod legacy_runtime;"));
    assert!(!settlement.contains("mod contract_runtime;"));
    assert!(
        !root
            .join("crates/trading-runtime/src/crowd_entry/settlement/legacy_runtime.rs")
            .exists()
    );
    assert!(
        !root
            .join("crates/trading-runtime/src/crowd_entry/settlement/contract_runtime.rs")
            .exists()
    );
    for (owner, helper) in [
        (&monte_carlo, "struct CrowdEntryMonteCarloSettlementRuntime"),
        (&monte_carlo, "struct CrowdEntryJointPathSettlementAdapter"),
        (&delivery, "fn optional_f64("),
    ] {
        assert!(owner.contains(helper), "{helper}");
        assert!(
            !settlement.contains(helper),
            "{helper} remains in settlement.rs"
        );
    }
    assert!(monte_carlo.contains("IdempotentCsvLedger::open("));
    assert!(!monte_carlo.contains("fn load_settlement_ids("));
    let production_owner = settlement
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("Crowd Entry settlement production owner");
    assert!(production_owner.lines().count() < 800);
    assert!(monte_carlo.lines().count() < 800);
    assert!(delivery.lines().count() < 100);
}

#[test]
fn m3_v3_calibration_delegates_fit_math_and_future_oos_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let calibration = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m2/calibration_v3.rs"),
    )
    .expect("M3 v3 calibration source");
    let fit = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m2/calibration_v3/fit.rs"),
    )
    .expect("M3 v3 fit module");
    let fit_math = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m2/calibration_v3/fit_math.rs"),
    )
    .expect("M3 v3 fit math module");
    let future_lifecycle = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m2/calibration_v3/future_lifecycle.rs"),
    )
    .expect("M3 v3 future OOS lifecycle module");
    let future_support = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_m2/calibration_v3/future_support.rs"),
    )
    .expect("M3 v3 future OOS support module");

    for module in ["fit", "fit_math", "future_lifecycle", "future_support"] {
        assert!(calibration.contains(&format!("mod {module};")), "{module}");
        assert!(
            calibration.contains(&format!("pub use {module}::*;")),
            "{module} public compatibility surface"
        );
    }
    for (owner, helper) in [
        (&fit, "fn fit_m3_v3_1_nested("),
        (&fit, "fn fit_m3_v3_calibrator("),
        (&fit_math, "fn fit_beta_parameters("),
        (&fit_math, "fn weighted_pava("),
        (&future_lifecycle, "fn update_m3_v3_future_oos("),
        (&future_support, "fn build_m3_v3_future_report("),
        (&future_support, "fn paired_improvement_interval("),
    ] {
        assert!(owner.contains(helper), "{helper}");
        assert!(
            !calibration.contains(helper),
            "{helper} remains in calibration_v3.rs"
        );
    }
    let production_owner = calibration
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("M3 v3 calibration production owner");
    assert!(production_owner.lines().count() < 800);
    for module in [&fit, &fit_math, &future_lifecycle, &future_support] {
        assert!(module.lines().count() < 800);
    }
}

#[test]
fn m0_dataset_delegates_artifacts_quality_sources_sqlite_and_admission() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dataset =
        fs::read_to_string(root.join("crates/trading-research/src/ten_minute_m0_dataset.rs"))
            .expect("M0 dataset source");
    let modules = [
        ("artifacts", "fn write_m0_dataset_artifacts("),
        ("quality", "fn audit_feature_eligibility("),
        ("microstructure", "fn load_microstructure_source_files("),
        ("sqlite_reconciliation", "struct M0SqliteSnapshotReader"),
        ("admission", "fn admit_m0_core_row("),
    ];

    for (module, helper) in modules {
        let source = fs::read_to_string(root.join(format!(
            "crates/trading-research/src/ten_minute_m0_dataset/{module}.rs"
        )))
        .unwrap_or_else(|error| panic!("M0 dataset {module} module: {error}"));
        assert!(dataset.contains(&format!("mod {module};")), "{module}");
        assert!(
            dataset.contains(&format!("pub use {module}::*;")),
            "{module} public compatibility surface"
        );
        assert!(source.contains(helper), "{helper}");
        assert!(
            !dataset.contains(helper),
            "{helper} remains in dataset owner"
        );
        assert!(source.lines().count() < 800, "{module}");
    }
    assert!(dataset.lines().count() < 800);
}

#[test]
fn path_risk_future_oos_uses_shared_persistence_and_locking() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_path_risk/future_oos.rs"),
    )
    .expect("Path Risk Future OOS source");
    let modules = [
        ("lifecycle", "fn initialize_path_risk_future_oos("),
        ("runtime_event", "fn advance_path_risk_runtime_event("),
        ("report", "fn build_path_risk_oos_report("),
        ("persistence", "fn append_coverage_settlement_rows("),
    ];

    for (module, helper) in modules {
        let source = fs::read_to_string(root.join(format!(
            "crates/trading-research/src/ten_minute_path_risk/future_oos/{module}.rs"
        )))
        .unwrap_or_else(|error| panic!("Path Risk Future OOS {module} module: {error}"));
        assert!(owner.contains(&format!("mod {module};")), "{module}");
        assert!(
            owner.contains(&format!("pub use {module}::*;")),
            "{module} public compatibility surface"
        );
        assert!(source.contains(helper), "{helper}");
        assert!(
            !owner.contains(helper),
            "{helper} remains in Future OOS owner"
        );
        assert!(source.lines().count() < 800, "{module}");
    }
    assert!(!owner.contains("mod locking;"));
    assert!(
        !root
            .join("crates/trading-research/src/ten_minute_path_risk/future_oos/locking.rs")
            .exists()
    );
    assert!(owner.contains("trading_infra::process_lock::RecoverablePidLock"));
    let persistence = fs::read_to_string(
        root.join("crates/trading-research/src/ten_minute_path_risk/future_oos/persistence.rs"),
    )
    .expect("Path Risk persistence source");
    for retired in [
        "fn write_json_atomic",
        "fn write_bytes_atomic",
        "fn initialize_csv",
        "fn ensure_csv",
        "fn csv_quote",
    ] {
        assert!(!persistence.contains(retired), "{retired}");
    }
    assert!(owner.lines().count() < 800);
}

#[test]
fn crowd_entry_display_delegates_status_review_live_settlement_and_evidence() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/display.rs"))
        .expect("Crowd Entry display owner");
    let modules = [
        ("status", "fn format_monte_carlo_heartbeat_line("),
        ("review", "fn format_failure_review("),
        ("contract_card", "fn format_contract_card("),
        ("settlement", "fn format_monte_carlo_settlement_line("),
        ("evidence", "fn format_registered_block("),
    ];
    for (module, helper) in modules {
        let source = fs::read_to_string(root.join(format!(
            "crates/trading-runtime/src/crowd_entry/display/{module}.rs"
        )))
        .unwrap_or_else(|error| panic!("Crowd Entry display {module}: {error}"));
        assert!(owner.contains(&format!("mod {module};")), "{module}");
        assert!(
            owner.contains(&format!("pub use {module}::*;")),
            "{module} compatibility surface"
        );
        assert!(source.contains(helper), "{helper}");
        assert!(!owner.contains(helper), "{helper} remains in display owner");
        assert!(source.lines().count() < 800, "{module}");
    }
    let settlement = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/display/settlement.rs"),
    )
    .expect("Crowd Entry live settlement display");
    assert!(!settlement.contains("fn format_contract_settlement_line("));
    assert!(owner.contains("#[cfg(test)]\nmod tests;"));
    assert!(owner.lines().count() < 800);
}

#[test]
fn lead5m_future_oos_delegates_report_lifecycle_admission_and_persistence() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner =
        fs::read_to_string(root.join("crates/trading-research/src/ten_minute_m0_lead5m_oos.rs"))
            .expect("Lead5m Future OOS owner");
    let modules = [
        ("report", "fn build_lead5m_future_report("),
        ("lifecycle", "fn update_lead5m_future_oos("),
        ("admission", "fn admit_future_row("),
        ("persistence", "fn persist_future_event("),
    ];
    for (module, helper) in modules {
        let source = fs::read_to_string(root.join(format!(
            "crates/trading-research/src/ten_minute_m0_lead5m_oos/{module}.rs"
        )))
        .unwrap_or_else(|error| panic!("Lead5m Future OOS {module}: {error}"));
        assert!(owner.contains(&format!("mod {module};")), "{module}");
        assert!(
            owner.contains(&format!("pub use {module}::*;")),
            "{module} compatibility surface"
        );
        assert!(source.contains(helper), "{helper}");
        assert!(!owner.contains(helper), "{helper} remains in Lead5m owner");
        assert!(source.lines().count() < 800, "{module}");
    }
    assert!(owner.lines().count() < 800);
}

#[test]
fn settlement_delivery_adapters_have_no_legacy_or_shadow_mode_branch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs",
        "crates/trading-runtime/src/app/poly_two_leg_settlement.rs",
        "crates/trading-runtime/src/app/cross_market_probability_settlement.rs",
        "crates/trading-runtime/src/app/alpha_context_settlement.rs",
        "crates/trading-runtime/src/app/paper_settlement.rs",
        "crates/trading-runtime/src/app/microstructure_settlement.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("settlement adapter");
        assert!(
            !source.contains("SettlementLaneMode"),
            "{relative} still branches on settlement ownership"
        );
    }
}

#[test]
fn settlement_configuration_has_no_executable_three_state_mode() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let settlement =
        fs::read_to_string(root.join("crates/trading-runtime/src/config/settlement.rs"))
            .expect("settlement configuration source");
    let config = fs::read_to_string(root.join("crates/trading-runtime/src/config.rs"))
        .expect("configuration owner");

    assert!(
        !settlement.contains("enum SettlementLaneMode")
            && !settlement.contains("SettlementLaneMode::"),
        "Settlement ownership is fixed to Kernel; a runtime mode type must not remain"
    );
    assert!(
        !config.contains("SettlementLaneMode::"),
        "semantic validation must not retain a retired ownership decision"
    );
}

#[test]
fn crowd_entry_dual_shadow_is_archive_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-runtime/src/crowd_entry/dual_shadow_archive.rs")
            .is_file(),
        "historical Dual Shadow schemas need a read-only archive owner"
    );
    for relative in [
        "crates/trading-runtime/src/crowd_entry/runtime.rs",
        "crates/trading-runtime/src/crowd_entry/runtime/snapshot_processing.rs",
        "crates/trading-runtime/src/crowd_entry/runtime/joint_path_processing.rs",
        "crates/trading-runtime/src/crowd_entry/settlement/monte_carlo_runtime.rs",
        "crates/trading-runtime/src/crowd_entry/settlement/task_drafts.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Crowd Entry production owner");
        for retired in [
            "dual_shadow_controller",
            "dual_shadow_recorder",
            "register_dual_shadow_",
            "evaluate_dual_shadow_frame",
        ] {
            assert!(
                !source.contains(retired),
                "{relative} retains retired execution symbol {retired}"
            );
        }
    }
}

#[test]
fn ten_minute_collector_has_no_legacy_settlement_queue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/ten_minute_pricing.rs"))
            .expect("ten-minute collector source");
    let production = source
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("ten-minute production owner");
    for retired in [
        "SettlementLaneMode",
        "pending_path",
        "fn persist_pending(",
        "fn reconcile_settled_pending(",
        "fn observe_price(",
    ] {
        assert!(!production.contains(retired), "retired owner: {retired}");
    }
    assert!(production.contains("kernel.register(&draft"));
}

#[test]
fn poly_two_leg_collector_has_no_legacy_settlement_queue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/poly_two_leg_samples.rs"))
            .expect("Poly two-leg collector source");
    for retired in [
        "SettlementLaneMode",
        "pending_path",
        "fn persist_pending(",
        "fn reconcile_settled_pending(",
        "fn observe_price(",
        "fn observe_agg_trades(",
    ] {
        assert!(!source.contains(retired), "retired owner: {retired}");
    }
    assert!(source.contains("kernel.register(&draft"));
}

#[test]
fn cross_market_collector_has_no_legacy_settlement_queue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/cross_market_probability.rs"))
            .expect("cross-market collector source");
    let production = source
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("cross-market production owner");
    for retired in [
        "SettlementLaneMode",
        "pending_path",
        "pending: VecDeque",
        "fn persist_json_atomic",
        "fn load_json_or_default",
    ] {
        assert!(!production.contains(retired), "retired owner: {retired}");
    }
    assert!(production.contains("kernel.register(&draft"));
}

#[test]
fn alpha_context_collector_has_no_legacy_settlement_queue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/alpha_context_samples.rs"))
            .expect("Alpha Context collector source");
    let collector_struct = source
        .split("pub(super) struct AlphaContextSampleCollector")
        .nth(1)
        .expect("Alpha Context collector")
        .split("}\n\n#[derive")
        .next()
        .expect("Alpha Context collector fields");
    let collector_impl = source
        .split("impl AlphaContextSampleCollector")
        .nth(1)
        .expect("Alpha Context collector implementation")
        .split("fn research_sample_ref")
        .next()
        .expect("Alpha Context collector owner");
    let production = format!("{collector_struct}\n{collector_impl}");
    for retired in [
        "SettlementLaneMode",
        "pending_path",
        "pending: VecDeque",
        "fn persist_pending(",
        "fn reconcile_settled_pending(",
    ] {
        assert!(!production.contains(retired), "retired owner: {retired}");
    }
    assert!(production.contains("kernel.register(&draft"));
}

#[test]
fn microstructure_collector_has_no_legacy_settlement_queue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/microstructure_samples.rs"))
            .expect("Microstructure collector source");
    let collector_struct = source
        .split("pub(super) struct MicrostructureSampleCollector")
        .nth(1)
        .expect("Microstructure collector")
        .split("}\n\n#[derive")
        .next()
        .expect("Microstructure collector fields");
    let collector_impl = source
        .split("impl MicrostructureSampleCollector")
        .nth(1)
        .expect("Microstructure collector implementation")
        .split("fn market_session")
        .next()
        .expect("Microstructure collector owner");
    let production = format!("{collector_struct}\n{collector_impl}");
    for retired in [
        "SettlementLaneMode",
        "pending_markouts",
        "pending_path",
        "emit_due_markouts",
        "checkpoint_pending_markouts",
    ] {
        assert!(!production.contains(retired), "retired owner: {retired}");
    }
    assert!(production.contains("kernel.register(&draft"));
}

#[test]
fn alpha_paper_runtime_has_no_legacy_settlement_queue() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = fs::read_to_string(root.join("crates/trading-runtime/src/app/paper.rs"))
        .expect("Alpha Paper runtime source");
    for retired in [
        "SettlementLaneMode",
        "pending_alpha_paper_settlements_path",
        "load_pending_alpha_paper_settlements",
        "persist_pending_alpha_paper_settlements",
        "settle_due_alpha_paper_samples",
        "settle_alpha_paper_at",
    ] {
        assert!(!source.contains(retired), "retired owner: {retired}");
    }
    assert!(source.contains("settlement_kernel.register(&draft"));
}

#[test]
fn crowd_entry_state_stores_use_shared_atomic_json_infrastructure() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = fs::read_to_string(root.join("crates/trading-runtime/src/crowd_entry/journal.rs"))
        .expect("Crowd Entry journal source");
    let production = source
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("Crowd Entry journal production owner");
    assert!(!production.contains("temporary_path"));
    assert!(production.contains("atomic_json::write_pretty_durable"));
}

#[test]
fn crowd_entry_artifacts_use_shared_atomic_json_infrastructure() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/crowd_entry/calibration.rs",
        "crates/trading-runtime/src/crowd_entry/failure_analysis.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Crowd Entry artifact owner");
        assert!(!source.contains(".tmp-"), "{relative}");
        assert!(
            source.contains("atomic_json::write_pretty_durable"),
            "{relative}"
        );
    }
}

#[test]
fn app_runtime_has_no_legacy_or_shadow_settlement_dispatch_branch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/mod.rs")).expect("app source");
    assert!(
        !source.contains("SettlementLaneMode::Shadow"),
        "runtime App must not execute retired shadow settlement branches"
    );
    assert!(
        !source.contains("reconcile_shadow"),
        "runtime App must not write legacy-vs-kernel shadow comparisons"
    );
    assert!(
        source.contains("dispatch_due_report("),
        "runtime App must dispatch settlement results through the Kernel"
    );
}

#[test]
fn oos_launchers_share_one_signal_and_child_lifecycle_library() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(root.join("scripts/lib/oos_supervisor.sh").is_file());
    for relative in [
        "scripts/start_ten_minute_m2_future_oos.sh",
        "scripts/start_ten_minute_m2_shadow.sh",
        "scripts/start_ten_minute_m4_future_oos.sh",
        "scripts/start_ten_minute_path_risk.sh",
        "scripts/start_ten_minute_path_risk_v2_future_oos.sh",
        "scripts/start_lead5m_future_oos.sh",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("OOS launcher");
        assert!(
            source.contains("scripts/lib/oos_supervisor.sh"),
            "{relative}"
        );
        assert!(source.contains("oos_supervisor_init"), "{relative}");
        assert!(!source.contains("request_stop() {"), "{relative}");
        assert!(!source.contains("run_child() {"), "{relative}");
    }
}

#[test]
fn lead5m_uses_shared_oos_lock_and_hash_kernel() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-research/src/ten_minute_m0_lead5m_oos.rs"))
            .expect("Lead5m OOS source");
    assert!(source.contains("trading_infra::process_lock::AdvisoryFileLock"));
    assert!(source.contains("oos_kernel::{sha256_hex, sha256_prefixed}"));
    assert!(!source.contains("struct FutureOosLock"));
    assert!(!source.contains("fn lock_file_exclusive"));
    assert!(!source.contains("fn sha256_hex"));
}

#[test]
fn research_process_locks_are_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/trading-core/src/oos_kernel.rs"))
        .expect("core OOS kernel");
    for retired in [
        "struct ExclusiveUpdateLock",
        "struct AdvisoryUpdateLock",
        "fn lock_file_exclusive",
    ] {
        assert!(!core.contains(retired), "{retired}");
    }

    for (relative, retired) in [
        (
            "crates/trading-research/src/ten_minute_m2/calibration_v3/future_support.rs",
            "struct M3V3UpdateLock",
        ),
        (
            "crates/trading-research/src/ten_minute_m2/live_shadow.rs",
            "struct M2LiveUpdateLock",
        ),
        (
            "crates/trading-research/src/microstructure_freeze.rs",
            "struct FreezeStateLock",
        ),
        (
            "crates/trading-research/src/cross_market_fusion_state.rs",
            "struct FusionStateLock",
        ),
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("research lock caller");
        assert!(!source.contains(retired), "{relative}: {retired}");
    }

    for relative in [
        "crates/trading-research/src/microstructure_freeze.rs",
        "crates/trading-research/src/cross_market_fusion_state.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("expiring lock caller");
        assert!(source.contains("ExpiringSentinelLock::acquire_for_artifact("));
        assert!(!source.contains("with_file_name(format!("));
    }

    for relative in [
        "crates/trading-research/src/ten_minute_m0_lead5m_oos.rs",
        "crates/trading-research/src/ten_minute_m2/live_shadow.rs",
        "crates/trading-research/src/microstructure_freeze.rs",
        "crates/trading-research/src/cross_market_fusion_state.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("OOS lock caller");
        assert!(source.contains("trading_infra::process_lock"), "{relative}");
    }

    let shared_lifecycle =
        fs::read_to_string(root.join("crates/trading-research/src/oos_lifecycle.rs"))
            .expect("shared OOS lifecycle");
    assert!(shared_lifecycle.contains("trading_infra::process_lock::ExclusiveSentinelLock"));
    for relative in [
        "crates/trading-research/src/ten_minute_m2/future_oos.rs",
        "crates/trading-research/src/ten_minute_m4/future_oos.rs",
        "crates/trading-research/src/ten_minute_m2/calibration_v3/future_lifecycle.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("shared OOS lock caller");
        assert!(source.contains(".acquire_update_lock("), "{relative}");
        assert!(
            !source.contains("trading_infra::process_lock"),
            "{relative}"
        );
    }
}

#[test]
fn cross_market_fusion_governance_is_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-research/src/cross_market_fusion_state.rs");
    assert!(owner.is_file(), "fusion governance owner is missing");

    assert!(
        !root
            .join("src/research/cross_market_fusion_state.rs")
            .exists()
    );
}

#[test]
fn realtime_three_state_classifier_is_owned_by_trading_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-core/src/three_state.rs")
            .is_file()
    );

    assert!(!root.join("src/research/three_state.rs").exists());

    for relative in [
        "crates/trading-runtime/src/app/microstructure_samples.rs",
        "crates/trading-runtime/src/app/liquidity_apply.rs",
        "crates/trading-runtime/src/app/alpha_context_samples.rs",
        "crates/trading-runtime/src/app/microstructure_samples/rows.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("three-state runtime caller");
        assert!(!source.contains("research::three_state"), "{relative}");
    }
}

#[test]
fn microstructure_research_family_is_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for name in [
        "microstructure_edge",
        "microstructure_asof_reversal",
        "microstructure_freeze",
    ] {
        assert!(
            root.join(format!("crates/trading-research/src/{name}.rs"))
                .is_file(),
            "missing research owner for {name}"
        );
        assert!(!root.join(format!("src/research/{name}.rs")).exists());
    }
}

#[test]
fn ten_minute_model_and_fair_inference_are_owned_by_trading_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-core/src/ten_minute_model.rs")
            .is_file()
    );
    assert!(
        root.join("crates/trading-core/src/ten_minute_fair_value.rs")
            .is_file()
    );
    for relative in [
        "crates/trading-runtime/src/features/ten_minute_model.rs",
        "crates/trading-runtime/src/alpha/ten_minute_fair_value.rs",
    ] {
        let compatibility = fs::read_to_string(root.join(relative)).expect("compatibility facade");
        assert!(
            compatibility.contains("pub use trading_core::"),
            "{relative}"
        );
        assert!(!compatibility.contains("pub fn predict_fair_probability"));
    }
}

#[test]
fn candidate_mining_and_fair_training_are_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        root.join("crates/trading-research/src/ten_minute_candidates/mod.rs")
            .is_file()
    );
    assert!(
        root.join("crates/trading-research/src/ten_minute_fair_value.rs")
            .is_file()
    );

    assert!(
        !root
            .join("src/research/ten_minute_candidates/mod.rs")
            .exists()
    );
    assert!(!root.join("src/research/ten_minute_fair_value.rs").exists());
}

#[test]
fn candidate_update_command_execution_is_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner =
        fs::read_to_string(root.join("crates/trading-research/src/command_dispatch/reports.rs"))
            .expect("Research report command owner");
    let adapter = fs::read_to_string(root.join("src/main/dispatch/research_reports.rs"))
        .expect("Research binary adapter");
    assert!(owner.contains("pub fn run_ten_minute_candidate_update("));
    assert!(adapter.contains("run_ten_minute_candidate_update("));
    assert!(!adapter.contains("candidate_state::apply_candidate_window("));
    assert!(!adapter.contains("persist_candidate_report_atomic("));
}

#[test]
fn cross_market_fusion_update_execution_is_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(
        root.join("crates/trading-research/src/command_dispatch/fusion_update.rs"),
    )
    .expect("Fusion update command owner");
    let adapter = fs::read_to_string(root.join("src/main/dispatch/research_reports.rs"))
        .expect("Research binary adapter");
    assert!(owner.contains("pub fn run_cross_market_fusion_update("));
    assert!(adapter.contains("run_cross_market_fusion_update("));
    assert!(!adapter.contains("cross_market_fusion_state::apply_fusion_window("));
    assert!(!adapter.contains("train_cross_market_model_suite("));
}

#[test]
fn shared_bootstrap_owns_compatibility_rng_and_resampling_loops() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/bootstrap.rs"))
        .expect("bootstrap owner");
    for symbol in [
        "iid_mean_ci_xorshift",
        "contiguous_block_mean_ci_xorshift",
        "contiguous_block_mean_ci_lcg_interpolated",
        "iid_mean_ci_xorshift_star",
        "iid_mean_ci_lcg_round",
        "iid_mean_ci_lcg_floor_count",
        "iid_mean_difference_ci_lcg_floor_count",
        "xorshift64",
        "legacy_percentile_interval",
    ] {
        assert!(owner.contains(&format!("fn {symbol}")), "{symbol}");
    }
    for relative in [
        "crates/trading-research/src/microstructure_asof_reversal.rs",
        "crates/trading-research/src/microstructure_edge.rs",
        "crates/trading-research/src/microstructure_freeze.rs",
        "crates/trading-research/src/ten_minute_fair_value.rs",
        "crates/trading-research/src/ten_minute_m0_validation.rs",
        "crates/trading-research/src/ten_minute_m2/calibration_v3/future_support.rs",
        "crates/trading-research/src/ten_minute_m2/future_oos.rs",
        "crates/trading-research/src/ten_minute_m2/training.rs",
        "crates/trading-research/src/ten_minute_candidates/state.rs",
        "crates/trading-research/src/poly_two_leg_report.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m_oos/report.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("bootstrap caller");
        assert!(source.contains("trading_core::bootstrap"), "{relative}");
        assert!(!source.contains("state ^= state << 13"), "{relative}");
        assert!(!source.contains("state ^= state >> 12"), "{relative}");
        assert!(
            !source.contains("wrapping_mul(6_364_136_223_846_793_005)"),
            "{relative}"
        );
    }
}

#[test]
fn shared_oos_kernel_owns_canonical_identity_hashing() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/oos_kernel.rs"))
        .expect("OOS identity kernel");
    assert!(owner.contains("pub fn canonical_serialized_bytes"));

    for relative in [
        "crates/trading-research/src/ten_minute_m2/future_oos.rs",
        "crates/trading-research/src/ten_minute_m2/calibration_v3/future_support.rs",
        "crates/trading-research/src/ten_minute_m4/future_oos.rs",
        "crates/trading-research/src/ten_minute_path_risk/future_oos/persistence.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("OOS identity consumer");
        assert!(source.contains("canonical_serialized_bytes"), "{relative}");
        assert!(
            !source.contains("let mut unsigned = identity.clone()"),
            "{relative}"
        );
        assert!(
            !source.contains("let mut canonical = identity.clone()"),
            "{relative}"
        );
    }
}

#[test]
fn core_owns_recent_series_sort_dedup_and_trimming() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/recent_series.rs"))
        .expect("recent series owner");
    assert!(owner.contains("pub fn sort_dedup_keep_recent_by_key"));

    for relative in [
        "crates/trading-infra/src/binance_rest.rs",
        "crates/trading-infra/src/backtest_cache.rs",
        "crates/trading-runtime/src/app/warmup.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("recent series consumer");
        assert!(
            source.contains("sort_dedup_keep_recent_by_key"),
            "{relative}"
        );
    }
    let backtest = fs::read_to_string(root.join("crates/trading-runtime/src/backtest.rs"))
        .expect("Backtest consumer");
    assert!(!backtest.contains("fn trim_sort_dedup_recent_local"));
    let infra = fs::read_to_string(root.join("crates/trading-infra/src/binance_rest.rs"))
        .expect("Binance REST consumer");
    assert!(!infra.contains("fn trim_sort_dedup_recent("));
}

#[test]
fn infra_owns_backtest_series_cache() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-infra/src/backtest_cache.rs"))
        .expect("Backtest cache owner");
    let runtime = fs::read_to_string(root.join("crates/trading-runtime/src/backtest.rs"))
        .expect("Backtest producer");
    for symbol in [
        "BacktestCacheOptions",
        "BacktestCacheKey",
        "BacktestSeriesCache",
    ] {
        assert!(owner.contains(&format!("struct {symbol}")), "{symbol}");
        assert!(!runtime.contains(&format!("struct {symbol}")), "{symbol}");
    }
    assert!(runtime.contains("pub use trading_infra::backtest_cache"));
}

#[test]
fn infra_owns_backtest_market_data_acquisition() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-infra/src/backtest_data.rs"))
        .expect("Backtest data acquisition owner");
    let runtime = fs::read_to_string(root.join("crates/trading-runtime/src/backtest.rs"))
        .expect("Backtest formula owner");
    for symbol in [
        "BacktestFetchPlan",
        "fetch_backtest_market_data",
        "resolve_backtest_oi_history",
        "should_fetch_backtest_oi_history",
    ] {
        assert!(owner.contains(symbol), "{symbol}");
    }
    assert!(runtime.contains("fetch_backtest_market_data"));
    assert!(!runtime.contains("async fn fetch_cached_continuous_klines"));
    assert!(!runtime.contains("async fn fetch_cached_spot_klines"));
}

#[test]
fn settlement_task_draft_construction_is_core_owned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/trading-core/src/settlement.rs"))
        .expect("settlement core owner");
    assert!(core.contains("pub fn new("));
    for relative in [
        "crates/trading-runtime/src/app/alpha_context_settlement.rs",
        "crates/trading-runtime/src/app/cross_market_probability_settlement.rs",
        "crates/trading-runtime/src/app/microstructure_settlement.rs",
        "crates/trading-runtime/src/app/paper_settlement.rs",
        "crates/trading-runtime/src/app/poly_two_leg_settlement.rs",
        "crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs",
        "crates/trading-runtime/src/crowd_entry/settlement/task_drafts.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("settlement adapter");
        assert!(source.contains("SettlementTaskDraft::new("), "{relative}");
        assert!(!source.contains("SettlementTaskDraft {"), "{relative}");
    }
}

#[test]
fn settlement_evidence_identity_target_validation_is_core_owned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/trading-core/src/settlement.rs"))
        .expect("settlement core owner");
    assert!(core.contains("pub fn ensure_matches("));
    for relative in [
        "crates/trading-runtime/src/app/alpha_context_settlement.rs",
        "crates/trading-runtime/src/app/cross_market_probability_settlement.rs",
        "crates/trading-runtime/src/app/microstructure_settlement.rs",
        "crates/trading-runtime/src/app/paper_settlement.rs",
        "crates/trading-runtime/src/app/poly_two_leg_settlement.rs",
        "crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("settlement adapter");
        assert!(source.contains("evidence.ensure_matches("), "{relative}");
        assert!(
            !source.contains("evidence.settlement_id == expected_id"),
            "{relative}"
        );
    }
}

#[test]
fn shared_probability_metrics_owns_optional_unweighted_auc() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/probability_metrics.rs"))
        .expect("probability metric owner");
    assert!(owner.contains("pub fn optional_binary_auc("));
    for relative in [
        "crates/trading-research/src/ten_minute_m0_lead5m.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m_oos/report.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("AUC caller");
        assert!(source.contains("probability_metrics::optional_binary_auc"));
        assert!(!source.contains("fn binary_auc("), "{relative}");
    }
}

#[test]
fn shared_probability_metrics_owns_soft_label_log_loss() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/probability_metrics.rs"))
        .expect("probability metric owner");
    assert!(owner.contains("pub fn binary_log_loss("));
    for relative in [
        "crates/trading-research/src/ten_minute_fair_value.rs",
        "crates/trading-research/src/ten_minute_m0_probability.rs",
        "crates/trading-research/src/ten_minute_m0_validation.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m_oos/report.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Log Loss caller");
        assert!(source.contains("probability_metrics::binary_log_loss"));
        assert!(!source.contains("fn binary_log_loss("), "{relative}");
    }
}

#[test]
fn shared_probability_calibration_owns_soft_ece_fit_and_confidence_summary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/probability_calibration.rs"))
        .expect("probability calibration owner");
    assert!(owner.contains("pub fn soft_calibration_summary("));
    for relative in [
        "crates/trading-research/src/ten_minute_m0_validation.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m_oos/report.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("calibration caller");
        assert!(source.contains("soft_calibration_summary"), "{relative}");
        assert!(!source.contains("fn calibration_regression("), "{relative}");
        assert!(!source.contains("let mut bins = vec!"), "{relative}");
        assert!(
            !source.contains("fit_weighted_logistic(&design"),
            "{relative}"
        );
    }
}

#[test]
fn retired_staircase_transition_exploration_has_an_auditable_recovery_record() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(!root.join("src/research/staircase_transition.rs").exists());
    assert!(!root.join("tests/staircase_transition.rs").exists());
    assert!(!root.join("tests/staircase_transition_research.rs").exists());
    let manifest = fs::read_to_string(root.join("docs/refactor/retired-research-modules.md"))
        .expect("research retirement manifest");
    assert!(manifest.contains("staircase_transition"));
    assert!(manifest.contains("pre-refactor-20260817"));
    assert!(manifest.contains("15dd37f6741112b389ac4277e8f9027065329cd0"));
}

#[test]
fn market_stream_reconnect_lifecycle_is_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/market_stream.rs");
    assert!(owner.is_file(), "runtime must own market stream reconnects");

    let compatibility =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/market_stream.rs"))
            .expect("market stream compatibility module");
    assert!(compatibility.contains("pub use crate::market_stream::*;"));
    assert!(!compatibility.contains("subscribe_market_stream"));

    let runtime_manifest = fs::read_to_string(root.join("crates/trading-runtime/Cargo.toml"))
        .expect("runtime manifest");
    assert!(runtime_manifest.contains("trading-infra"));
    assert!(!runtime_manifest.contains("trading-research"));
}

#[test]
fn realized_volatility_facts_are_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-core/src/realized_volatility.rs");
    assert!(owner.is_file(), "core must own realized volatility facts");

    let compatibility = fs::read_to_string(root.join("src/liquidity/volatility.rs"))
        .expect("volatility compatibility module");
    assert!(compatibility.contains("pub use trading_core::realized_volatility::*;"));
    assert!(!compatibility.contains("struct RealizedVolatilityTracker"));
}

#[test]
fn liquidity_domain_and_deterministic_maps_are_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for owner in [
        "crates/trading-core/src/liquidity_domain.rs",
        "crates/trading-core/src/liquidation_map.rs",
        "crates/trading-core/src/retail_crowding.rs",
    ] {
        assert!(root.join(owner).is_file(), "missing core owner: {owner}");
    }

    for (compatibility, expected, forbidden) in [
        (
            "src/liquidity/domain/types.rs",
            "pub use trading_core::liquidity_domain::*;",
            "pub struct LiquidityMap",
        ),
        (
            "src/liquidation_map.rs",
            "pub use trading_core::liquidation_map::*;",
            "pub fn estimate_liquidation_map",
        ),
        (
            "src/observation/retail_crowding.rs",
            "pub use trading_core::retail_crowding::*;",
            "pub struct RetailCrowdingSnapshot",
        ),
    ] {
        let source = fs::read_to_string(root.join(compatibility)).expect("compatibility module");
        assert!(source.contains(expected), "{compatibility}");
        assert!(!source.contains(forbidden), "{compatibility}");
    }

    let orderbook = fs::read_to_string(root.join("crates/trading-infra/src/orderbook.rs"))
        .expect("infra orderbook");
    assert!(orderbook.contains("trading_core::liquidity_domain::OrderBookStatus"));
    assert!(!orderbook.contains("pub enum OrderBookStatus"));
}

#[test]
fn open_interest_public_contract_is_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-core/src/open_interest.rs");
    assert!(owner.is_file(), "core must own the OI wire contract");

    let runtime = fs::read_to_string(root.join("crates/trading-runtime/src/open_interest.rs"))
        .expect("open-interest runtime owner");
    assert!(runtime.contains("pub use trading_core::open_interest"));
    assert!(!runtime.contains("pub struct OpenInterestSnapshotV1"));
    assert!(!runtime.contains("pub enum OpenInterestAvailabilityV1"));

    let facade = fs::read_to_string(root.join("src/open_interest.rs"))
        .expect("open-interest compatibility adapter");
    assert!(facade.contains("pub use trading_runtime::open_interest::*;"));
}

#[test]
fn deterministic_liquidity_microstructure_is_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-core/src/liquidity_microstructure.rs");
    assert!(
        owner.is_file(),
        "core must own depth behavior classification"
    );

    let compatibility = fs::read_to_string(root.join("src/liquidity/microstructure.rs"))
        .expect("microstructure compatibility module");
    assert!(compatibility.contains("pub use trading_core::liquidity_microstructure::*;"));
    assert!(compatibility.contains("mod persistence;"));
    assert!(!compatibility.contains("pub struct DepthBehaviorSnapshotV1"));
}

#[test]
fn liquidity_service_wire_contract_is_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-core/src/liquidity_service.rs");
    assert!(owner.is_file(), "core must own the liquidity wire schema");

    let runtime_contracts =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/service/contracts.rs"))
            .expect("runtime liquidity service contract adapter");
    assert!(runtime_contracts.contains("pub use trading_core::liquidity_service::*;"));
    let compatibility = fs::read_to_string(root.join("src/liquidity/service/contracts.rs"))
        .expect("liquidity service compatibility module");
    assert_eq!(
        compatibility.trim(),
        "pub use trading_runtime::liquidity::service::contracts::*;"
    );
}

#[test]
fn liquidity_runtime_neutral_state_and_events_are_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for owner in [
        "crates/trading-core/src/rolling_buffer.rs",
        "crates/trading-core/src/liquidity_engine.rs",
    ] {
        assert!(root.join(owner).is_file(), "missing core owner: {owner}");
    }

    let rolling = fs::read_to_string(root.join("src/buffer/rolling.rs"))
        .expect("rolling buffer compatibility module");
    assert!(rolling.contains("pub use trading_core::rolling_buffer::*;"));
    assert!(!rolling.contains("pub struct RollingBuffer"));

    let events = fs::read_to_string(root.join("src/liquidity/engine/events.rs"))
        .expect("liquidity event compatibility module");
    assert!(events.contains("pub use trading_core::liquidity_engine::build_api_events;"));
    assert!(!events.contains("pub fn build_api_events"));

    let api = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/service/api.rs"))
        .expect("runtime liquidity API adapter");
    assert!(api.contains("pub use trading_core::liquidity_engine"));
    assert!(!api.contains("pub struct LiquidityServiceHealthV1"));
}

#[test]
fn liquidity_health_policy_and_calculation_are_owned_by_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/liquidity_engine.rs"))
        .expect("core liquidity engine owner");
    for required in [
        "pub struct LiquidityHealthPolicy",
        "pub fn build_liquidity_service_health",
        "pub fn missing_liquidity_feeds",
        "pub fn high_confidence_liquidity_ready",
    ] {
        assert!(
            owner.contains(required),
            "missing core health API: {required}"
        );
    }

    let service =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/service/mod.rs"))
            .expect("runtime liquidity service adapter");
    assert!(service.contains("build_liquidity_service_health"));
    assert!(!service.contains("fn feed_latency_is_fresh"));
    assert!(!service.contains("fn missing_liquidity_feeds"));

    let readiness =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/liquidity_readiness.rs"))
            .expect("app liquidity readiness adapter");
    assert!(readiness.contains("trading_core::liquidity_engine"));
    assert!(!readiness.contains("fn feed_latency_is_fresh"));
}

#[test]
fn liquidity_http_lifecycle_is_owned_by_runtime_without_root_dependency() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_http.rs");
    assert!(owner.is_file(), "runtime must own liquidity HTTP lifecycle");

    let runtime = fs::read_to_string(owner).expect("runtime liquidity HTTP owner");
    assert!(runtime.contains("pub trait LiquidityServiceHandle"));
    assert!(runtime.contains("pub async fn serve"));
    assert!(!runtime.contains("trading_system"));
    assert!(!runtime.contains("crate::config::Config"));

    let compatibility = fs::read_to_string(root.join("src/liquidity/service/http.rs"))
        .expect("root liquidity HTTP compatibility surface");
    assert_eq!(
        compatibility.trim(),
        "pub use trading_runtime::liquidity::service::http::*;"
    );
    assert!(!compatibility.contains("axum::serve"));
    assert!(!compatibility.contains("crate::shutdown"));
}

#[test]
fn liquidity_service_assembly_and_cli_are_physically_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for owner in [
        "crates/trading-runtime/src/liquidity/engine/mod.rs",
        "crates/trading-runtime/src/liquidity/service/mod.rs",
        "crates/trading-runtime/src/liquidity/runtime.rs",
    ] {
        assert!(root.join(owner).is_file(), "missing runtime owner: {owner}");
    }

    let cli = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/runtime.rs"))
        .expect("runtime liquidity CLI owner");
    assert!(cli.contains("pub async fn watch_liquidity"));
    assert!(cli.contains("pub async fn serve_liquidity"));
    assert!(!cli.contains("trading_system"));

    for (facade, expected) in [
        (
            "src/liquidity/runtime.rs",
            "pub use trading_runtime::liquidity::runtime::*;",
        ),
        (
            "src/liquidity/engine/mod.rs",
            "pub use trading_runtime::liquidity::engine::*;",
        ),
        (
            "src/liquidity/levels.rs",
            "pub use trading_runtime::liquidity::levels::*;",
        ),
        (
            "src/liquidity/monitor.rs",
            "pub use trading_runtime::liquidity::monitor::*;",
        ),
        (
            "src/liquidity/tape_recorder.rs",
            "pub use trading_runtime::liquidity::tape_recorder::*;",
        ),
        (
            "src/liquidity/wall_state.rs",
            "pub use trading_runtime::liquidity::wall_state::*;",
        ),
    ] {
        let contents = fs::read_to_string(root.join(facade)).expect("root liquidity facade");
        assert_eq!(contents.trim(), expected, "facade drifted: {facade}");
    }
}

#[test]
fn liquidity_display_is_physically_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_display.rs");
    assert!(
        owner.is_file(),
        "runtime must own liquidity display formatting"
    );

    let runtime = fs::read_to_string(owner).expect("runtime liquidity display owner");
    assert!(runtime.contains("pub fn format_liquidity_map"));
    assert!(runtime.contains("pub fn format_liquidity_watch_frame"));
    assert!(!runtime.contains("trading_system"));
    assert!(!runtime.contains("crate::config::Config"));

    let compatibility = fs::read_to_string(root.join("src/liquidity/display.rs"))
        .expect("root liquidity display compatibility surface");
    assert!(compatibility.contains("pub use trading_runtime::liquidity_display::*;"));
    assert!(!compatibility.contains("fn format_liquidity_map"));
}

#[test]
fn liquidity_monitor_is_owned_by_runtime_with_dynamic_policy_adapter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_monitor.rs");
    assert!(owner.is_file(), "runtime must own liquidity monitoring");

    let runtime = fs::read_to_string(owner).expect("runtime liquidity monitor owner");
    assert!(runtime.contains("pub struct LiquidityMonitorPolicy"));
    assert!(runtime.contains("pub fn build_monitor_snapshot_with_policy"));
    assert!(!runtime.contains("trading_system"));
    assert!(!runtime.contains("crate::config::Config"));

    let adapter = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/monitor.rs"))
        .expect("runtime liquidity monitor policy adapter");
    assert!(adapter.contains("pub use crate::liquidity_monitor::*;"));
    assert!(adapter.contains("LiquidityMonitorPolicy"));
    assert!(adapter.contains("let liquidity = &config.liquidity;"));
    assert!(!adapter.contains("struct AggTradeSample"));
}

#[test]
fn liquidity_wall_confirmation_is_v2_only_without_config_coupling() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_signals.rs");
    assert!(owner.is_file(), "runtime must own V2 wall projection");

    let runtime = fs::read_to_string(owner).expect("runtime V2 wall projection owner");
    assert!(runtime.contains("pub fn confirmed_wall_observations"));
    assert!(runtime.contains("LiquidityApiSnapshotV2"));
    assert!(!runtime.contains("detect_high_signal"));
    assert!(!runtime.contains("update_pinned_signal"));
    assert!(!runtime.contains("PinnedHighSignal"));
    assert!(!runtime.contains("Config"));
    assert!(!runtime.contains("trading_system"));
    assert!(!root.join("src/liquidity/engine/signals.rs").exists());

    let driver = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_driver.rs"))
        .expect("runtime liquidity driver");
    assert!(driver.contains("liquidity_engine_snapshot"));
    let engine =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/engine/mod.rs"))
            .expect("runtime liquidity engine adapter");
    assert!(!engine.contains("mod signals;"));
}

#[test]
fn liquidity_v1_wall_state_is_read_only_historical_compatibility() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_wall_state.rs");
    assert!(
        owner.is_file(),
        "V1 historical state reader must remain available"
    );

    let runtime = fs::read_to_string(owner).expect("runtime wall-state owner");
    assert!(runtime.contains("pub struct WallStateFile"));
    assert!(runtime.contains("pub fn load_historical_wall_state"));
    assert!(!runtime.contains("fn apply_watch"));
    assert!(!runtime.contains("fn apply_snapshot"));
    assert!(!runtime.contains("fn build_key"));
    let production = runtime.split("#[cfg(test)]").next().unwrap();
    assert!(production.contains("atomic_json::read"));
    assert!(!production.contains("atomic_json::write"));
    assert!(!runtime.contains("Config"));
    assert!(!runtime.contains("trading_system"));

    let adapter =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/wall_state.rs"))
            .expect("runtime wall-state policy adapter");
    assert!(adapter.contains("pub use crate::liquidity_wall_state::*;"));
    assert!(!adapter.contains("policy_from_config"));
    assert!(!adapter.contains("struct WallStateEntry"));
}

#[test]
fn live_liquidity_cli_and_snapshots_do_not_execute_v1_wall_signals() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in [
        "liquidity_bootstrap.rs",
        "liquidity_engine_snapshot.rs",
        "liquidity_engine_state.rs",
    ] {
        let source =
            fs::read_to_string(root.join("crates/trading-runtime/src").join(path)).unwrap();
        for retired in [
            "detect_high_signal",
            "update_pinned_signal",
            "state.pinned_signal",
            "pub pinned_signal:",
        ] {
            assert!(!source.contains(retired), "{path} still executes {retired}");
        }
    }
    let cli =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/runtime.rs")).unwrap();
    assert!(cli.contains("subscribe_wall_v2_snapshots"));
    assert!(cli.contains("subscribe_wall_v2_events"));
    assert!(cli.contains("format_wall_v2_frame"));
    assert!(!cli.contains("format_liquidity_watch_frame"));
    assert!(!cli.contains("pinned_high_signal"));
}

#[test]
fn liquidity_runtime_does_not_execute_retired_v1_wall_state_or_scores() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/liquidity_engine_state.rs",
        "crates/trading-runtime/src/liquidity_bootstrap.rs",
        "crates/trading-runtime/src/liquidity_engine_snapshot.rs",
        "crates/trading-runtime/src/liquidity_driver.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("runtime source");
        assert!(
            !source.contains("WallStateStore"),
            "{relative} still executes the retired V1 wall state"
        );
    }

    let monitor = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_monitor.rs"))
        .expect("runtime liquidity monitor");
    for retired in [
        "build_wall_events",
        "classify_wall_quality",
        "spoof_score",
        "absorption_score",
    ] {
        assert!(
            !monitor.contains(retired),
            "runtime monitor still executes retired wall logic: {retired}"
        );
    }
    let levels = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_levels.rs"))
        .expect("runtime liquidity levels");
    for retired in [
        "bucket_notional",
        "add_orderbook_walls",
        "band_largest_wall",
        "profile_band_bps",
        "wall_median_multiplier",
    ] {
        assert!(
            !levels.contains(retired),
            "runtime level detector still executes {retired}"
        );
    }
}

#[test]
fn feed_slo_contract_and_jsonl_persistence_are_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-infra/src/feed_slo.rs");
    assert!(
        owner.is_file(),
        "infra must own the shared feed SLO contract"
    );

    let infra = fs::read_to_string(owner).expect("infra feed SLO owner");
    assert!(infra.contains("pub struct FeedObservation"));
    assert!(infra.contains("pub struct FeedSloSummary"));
    assert!(infra.contains("pub fn append_feed_observation_jsonl"));
    assert!(infra.contains("crate::storage::jsonl::append"));
    assert!(!infra.contains("trading_system"));

    let facade = fs::read_to_string(root.join("src/slo.rs")).expect("root SLO facade");
    assert_eq!(facade.trim(), "pub use trading_infra::feed_slo::*;");
}

#[test]
fn depth_tape_recorder_is_owned_by_infra_with_dynamic_config_adapter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-infra/src/depth_tape_recorder.rs");
    assert!(owner.is_file(), "infra must own the depth tape recorder");

    let infra = fs::read_to_string(owner).expect("infra depth tape recorder owner");
    assert!(infra.contains("pub struct DepthTapeRecorderConfig"));
    assert!(infra.contains("pub struct DepthTapeRecorder"));
    assert!(!infra.contains("crate::config::Config"));
    assert!(!infra.contains("trading_system"));

    let adapter =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/tape_recorder.rs"))
            .expect("runtime depth tape recorder adapter");
    assert!(adapter.contains("pub use trading_infra::depth_tape_recorder::*;"));
    assert!(adapter.contains("pub fn config_from_config"));
    assert!(!adapter.contains("struct DepthTapeRecorderAtomicStats"));
}

#[test]
fn liquidity_level_calculation_is_owned_by_runtime_with_complete_dynamic_policy() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_levels.rs");
    assert!(
        owner.is_file(),
        "runtime must own liquidity level calculation"
    );

    let runtime = fs::read_to_string(owner).expect("runtime liquidity level owner");
    assert!(runtime.contains("pub struct LiquidityLevelPolicy"));
    assert!(runtime.contains("pub fn build_liquidity_map"));
    assert!(!runtime.contains("Config"));
    assert!(!runtime.contains("trading_system"));

    let adapter = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/levels.rs"))
        .expect("runtime liquidity level policy adapter");
    assert!(adapter.contains("pub use crate::liquidity_levels::*;"));
    assert!(adapter.contains("pub fn policy_from_config"));
    for field in [
        "range_window_1m",
        "swing_left_right",
        "equal_level_tolerance_bps",
        "wall_search_bps",
        "top_n_levels",
        "profile_top_n",
    ] {
        assert!(
            adapter.contains(field),
            "dynamic policy must preserve {field}"
        );
    }
}

#[test]
fn storage_maintenance_and_rotation_are_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-infra/src/storage_maintenance.rs");
    assert!(owner.is_file(), "infra must own storage maintenance");

    let infra = fs::read_to_string(owner).expect("infra storage maintenance owner");
    assert!(infra.contains("pub struct StorageMaintenance"));
    assert!(infra.contains("pub struct StorageRetention"));
    assert!(infra.contains("pub fn rotate_compressed_if_needed"));
    assert!(infra.contains("crate::feed_slo::append_feed_observation_jsonl"));
    assert!(!infra.contains("trading_system"));

    let facade = fs::read_to_string(root.join("src/storage.rs")).expect("root storage facade");
    assert_eq!(
        facade.trim(),
        "pub use trading_infra::storage_maintenance::*;"
    );
}

#[test]
fn open_interest_refresh_state_is_owned_by_runtime_with_dynamic_policy_adapter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/open_interest.rs");
    assert!(
        owner.is_file(),
        "runtime must own open-interest refresh state"
    );

    let runtime = fs::read_to_string(owner).expect("runtime open-interest owner");
    assert!(runtime.contains("pub struct OpenInterestFeedState"));
    assert!(runtime.contains("pub struct OiRefreshOutcome"));
    assert!(runtime.contains("pub fn spawn_open_interest_refresh"));
    assert!(!runtime.contains("Config"));
    assert!(!runtime.contains("trading_system"));

    let adapter =
        fs::read_to_string(root.join("crates/trading-runtime/src/open_interest_policy.rs"))
            .expect("runtime open-interest policy adapter");
    assert!(adapter.contains("pub fn oi_refresh_timeout"));
    assert!(adapter.contains("config.oi.refresh_timeout_ms"));
    assert!(adapter.contains("refresh_retry_delays_ms"));
}

#[test]
fn liquidity_engine_mutable_state_is_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_engine_state.rs");
    assert!(owner.is_file(), "runtime must own liquidity engine state");

    let runtime = fs::read_to_string(owner).expect("runtime liquidity engine state owner");
    assert!(runtime.contains("pub struct LiquidityEngineState"));
    assert!(runtime.contains("pub struct LiquidityEngineStatePolicy"));
    assert!(runtime.contains("pub fn new("));
    assert!(runtime.contains("pub open_interest: OpenInterestFeedState"));
    assert!(!runtime.contains("crate::config"));
    assert!(!runtime.contains("trading_system"));

    let facade =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/engine/state.rs"))
            .expect("runtime liquidity engine state adapter");
    assert!(facade.contains("pub use crate::liquidity_engine_state::*;"));
    assert!(facade.contains("pub fn policy_from_config"));
    assert!(facade.contains("kline_1m"));
    assert!(!facade.contains("wall_state_save_interval_secs"));
    assert!(facade.contains("depth_behavior_window_secs"));
}

#[test]
fn liquidity_engine_snapshot_is_owned_by_runtime_with_complete_dynamic_policy() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_engine_snapshot.rs");
    assert!(
        owner.is_file(),
        "runtime must own liquidity snapshot calculation"
    );

    let runtime = fs::read_to_string(owner).expect("runtime liquidity snapshot owner");
    assert!(runtime.contains("pub struct LiquiditySnapshotPolicy"));
    assert!(runtime.contains("pub fn build_engine_snapshot_with_policy"));
    assert!(!runtime.contains("crate::config"));
    assert!(!runtime.contains("trading_system"));

    let adapter =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/engine/snapshot.rs"))
            .expect("runtime liquidity snapshot policy adapter");
    assert!(adapter.contains("pub use crate::liquidity_engine_snapshot::*;"));
    assert!(adapter.contains("pub fn policy_from_config"));
    for field in [
        "futures_pair",
        "max_signal_latency_ms",
        "max_orderbook_age_ms",
        "stale_after_secs",
    ] {
        assert!(
            adapter.contains(field),
            "dynamic policy must preserve {field}"
        );
    }
}

#[test]
fn liquidity_ingest_and_reconnect_are_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_ingest.rs");
    assert!(
        owner.is_file(),
        "runtime must own liquidity ingest lifecycle"
    );

    let runtime = fs::read_to_string(owner).expect("runtime liquidity ingest owner");
    assert!(runtime.contains("pub async fn run_futures_stream"));
    assert!(runtime.contains("pub async fn run_depth_stream"));
    assert!(runtime.contains("struct ReconnectBackoff"));
    assert!(runtime.contains("pub fn apply_futures_message"));
    assert!(!runtime.contains("trading_system"));
    assert!(!runtime.contains("crate::config"));

    let facade = fs::read_to_string(root.join("src/liquidity/engine/ingest.rs"))
        .expect("root liquidity ingest facade");
    assert_eq!(
        facade.trim(),
        "pub use trading_runtime::liquidity_ingest::*;"
    );
}

#[test]
fn liquidity_bootstrap_snapshot_assembly_is_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_bootstrap.rs");
    assert!(
        owner.is_file(),
        "runtime must own liquidity bootstrap assembly"
    );

    let runtime = fs::read_to_string(owner).expect("runtime liquidity bootstrap owner");
    assert!(runtime.contains("pub fn build_initial_snapshot_with_policy"));
    assert!(runtime.contains("pub fn build_single_snapshot_from_seed"));
    assert!(!runtime.contains("BinanceRestClient"));
    assert!(!runtime.contains("crate::config"));
    assert!(!runtime.contains("trading_system"));

    let adapter =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/engine/bootstrap.rs"))
            .expect("runtime liquidity bootstrap adapter");
    assert!(adapter.contains("pub use crate::liquidity_bootstrap::*;"));
    assert!(adapter.contains("build_single_snapshot_from_seed"));
    assert!(adapter.contains("snapshot::policy_from_config"));
}

#[test]
fn liquidity_watch_lifecycle_is_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_watch.rs");
    assert!(
        owner.is_file(),
        "runtime must own liquidity watch lifecycle"
    );

    let runtime = fs::read_to_string(owner).expect("runtime liquidity watch owner");
    assert!(runtime.contains("pub struct LiquidityWatchHandle"));
    assert!(runtime.contains("pub struct LiquidityTaskSet"));
    assert!(runtime.contains("pub struct LiquidityRuntime"));
    assert!(runtime.contains("pub async fn shutdown"));
    assert!(!runtime.contains("trading_system"));

    let engine =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/engine/mod.rs"))
            .expect("runtime liquidity engine");
    assert!(engine.contains("pub use crate::liquidity_watch::*;"));
    assert!(!engine.contains("struct LiquidityTaskSet"));
    assert!(!engine.contains("struct LiquidityRuntime"));
}

#[test]
fn liquidity_driver_policy_and_fallback_logic_are_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_driver_policy.rs");
    assert!(owner.is_file(), "runtime must own liquidity driver policy");

    let runtime = fs::read_to_string(owner).expect("runtime liquidity driver policy owner");
    assert!(runtime.contains("pub struct LiquidityDriverPolicy"));
    assert!(runtime.contains("pub fn build_liquidity_stream_urls"));
    assert!(runtime.contains("pub fn rest_fallback_retry_delay_after_error"));
    assert!(runtime.contains("pub fn depth_resync_delay_for_failure"));
    assert!(!runtime.contains("crate::config"));
    assert!(!runtime.contains("trading_system"));

    let adapter = fs::read_to_string(
        root.join("crates/trading-runtime/src/liquidity/engine/driver_policy.rs"),
    )
    .expect("runtime liquidity driver policy adapter");
    assert!(adapter.contains("pub use crate::liquidity_driver_policy::*;"));
    assert!(adapter.contains("pub fn policy_from_config"));
    for field in [
        "futures_pair",
        "futures_contract_type",
        "depth_speed",
        "depth_ws_idle_timeout_ms",
        "book_ticker_ws_idle_timeout_ms",
        "agg_trade_ws_idle_timeout_ms",
        "liquidation_ws_idle_timeout_ms",
        "book_ticker_rest_fallback_timeout_ms",
        "agg_trade_rest_fallback_timeout_ms",
    ] {
        assert!(
            adapter.contains(field),
            "dynamic policy must preserve {field}"
        );
    }
}

#[test]
fn liquidity_depth_delta_classification_is_owned_by_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_depth_delta.rs");
    assert!(
        owner.is_file(),
        "runtime must own depth delta classification"
    );

    let runtime = fs::read_to_string(owner).expect("runtime depth delta owner");
    assert!(runtime.contains("pub fn build_depth_delta_tape_rows"));
    assert!(runtime.contains("fn executed_depth_levels"));
    assert!(!runtime.contains("crate::config"));
    assert!(!runtime.contains("trading_system"));

    let driver = fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_driver.rs"))
        .expect("runtime liquidity driver");
    let analysis =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity_depth_analysis.rs"))
            .expect("ordered runtime depth analysis owner");
    assert!(analysis.contains("mod delta;"));
    let attribution = fs::read_to_string(
        root.join("crates/trading-runtime/src/liquidity_depth_analysis_delta.rs"),
    )
    .expect("runtime delayed attribution owner");
    assert!(
        attribution.contains("liquidity_depth_delta::build_depth_delta_tape_rows_exchange_time")
    );
    assert!(driver.contains("analysis_worker.offer_tagged(true"));
    assert!(driver.contains("TaskKind::Depth"));
    assert!(!driver.contains("build_depth_delta_tape_rows("));
    assert!(!driver.contains("fn executed_depth_levels"));
}

#[test]
fn liquidity_main_event_driver_is_owned_by_runtime_with_dynamic_policy_adapter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-runtime/src/liquidity_driver.rs");
    assert!(
        owner.is_file(),
        "runtime must own the liquidity event driver"
    );

    let runtime = fs::read_to_string(owner).expect("runtime liquidity event driver owner");
    assert!(runtime.contains("pub struct LiquidityWatchPolicy"));
    assert!(runtime.contains("pub async fn watch"));
    assert!(runtime.contains("tokio::select!"));
    assert!(!runtime.contains("crate::config"));
    assert!(!runtime.contains("trading_system"));

    let engine =
        fs::read_to_string(root.join("crates/trading-runtime/src/liquidity/engine/mod.rs"))
            .expect("runtime liquidity engine adapter");
    assert!(engine.contains("crate::liquidity_driver"));
    assert!(engine.contains("fn watch_policy_from_config"));
    assert!(!engine.contains("tokio::select!"));
    assert!(
        engine.lines().count() <= 180,
        "runtime engine assembly must remain a thin adapter"
    );
}

#[test]
fn depth_compact_archive_is_physically_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-infra/src/depth_compact_archive.rs");
    assert!(owner.is_file(), "infra must own compact depth persistence");

    let infra = fs::read_to_string(owner).expect("infra compact depth owner");
    let writer =
        fs::read_to_string(root.join("crates/trading-infra/src/depth_compact_archive/writer.rs"))
            .expect("infra compact depth writer owner");
    assert!(infra.contains("pub use writer::DepthCompactArchiveWriter"));
    assert!(writer.contains("pub struct DepthCompactArchiveWriter"));
    assert!(infra.contains("pub fn load_compact_depth_range"));
    assert!(!infra.contains("trading_system"));

    let compatibility = fs::read_to_string(root.join("src/liquidity/depth_compact_archive.rs"))
        .expect("root compact depth compatibility surface");
    assert!(compatibility.contains("pub use trading_infra::depth_compact_archive::*;"));
    assert!(!compatibility.contains("struct DepthCompactArchiveWriter"));
}

#[test]
fn runtime_app_does_not_depend_on_research_implementations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut violations = Vec::new();
    rust_sources(
        &root.join("crates/trading-runtime/src/app"),
        &mut violations,
    );
    let violations = violations
        .into_iter()
        .filter_map(|path| {
            let source = fs::read_to_string(&path).ok()?;
            (source.contains("crate::research::") || source.contains("trading_research::")).then(
                || {
                    path.strip_prefix(root)
                        .unwrap_or(&path)
                        .display()
                        .to_string()
                },
            )
        })
        .collect::<Vec<_>>();
    assert!(
        violations.is_empty(),
        "runtime App must not depend on research implementations or types: {violations:?}"
    );

    let config = fs::read_to_string(root.join("crates/trading-runtime/src/config/research.rs"))
        .expect("root research config compatibility surface");
    assert!(!config.contains("trading_research::"));
}

#[test]
fn settlement_csv_reconciliation_is_owned_by_infra() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = root.join("crates/trading-infra/src/settlement_csv.rs");
    assert!(
        owner.is_file(),
        "infra must own settlement CSV reconciliation"
    );

    let infra = fs::read_to_string(owner).expect("infra settlement CSV owner");
    assert!(infra.contains("pub struct CsvDeliveryIndex"));
    assert!(infra.contains("pub fn load_csv_composite_ids"));
    assert!(infra.contains("pub fn load_csv_max_usize_pair"));
    assert!(!infra.contains("trading_system"));
    assert!(
        !root
            .join("crates/trading-runtime/src/app/settlement_reconciliation.rs")
            .exists(),
        "App must not retain a duplicate settlement CSV owner"
    );
}

#[test]
fn settlement_domain_and_kernel_have_physical_crate_owners() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/trading-core/src/settlement.rs"))
        .expect("Core Settlement domain owner");
    assert!(core.contains("pub enum SettlementLane"));
    assert!(core.contains("pub struct SettlementId"));

    let infra = fs::read_to_string(root.join("crates/trading-infra/src/settlement/mod.rs"))
        .expect("Infra Settlement Kernel owner");
    assert!(infra.contains("pub use store::"));
    assert!(infra.contains("pub use engine::SettlementKernel"));

    let facade = fs::read_to_string(root.join("src/settlement/mod.rs"))
        .expect("root Settlement compatibility facade");
    assert_eq!(facade.trim(), "pub use trading_infra::settlement::*;");
    for retired in [
        "src/settlement/adapter.rs",
        "src/settlement/dispatcher.rs",
        "src/settlement/engine.rs",
        "src/settlement/health.rs",
        "src/settlement/maintenance.rs",
        "src/settlement/model.rs",
        "src/settlement/schema.rs",
        "src/settlement/shadow.rs",
        "src/settlement/store.rs",
        "src/settlement/trace.rs",
    ] {
        assert!(
            !root.join(retired).exists(),
            "retired root owner remains: {retired}"
        );
    }
}

#[test]
fn kernel_csv_adapters_share_failure_safe_delivery_lifecycle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/app/alpha_context_settlement.rs",
        "crates/trading-runtime/src/app/cross_market_probability_settlement.rs",
        "crates/trading-runtime/src/app/microstructure_settlement.rs",
        "crates/trading-runtime/src/app/paper_settlement.rs",
        "crates/trading-runtime/src/app/poly_two_leg_settlement.rs",
        "crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Kernel CSV adapter");
        assert!(
            source.contains(".deliver_once("),
            "{relative} must use the shared failure-safe delivery lifecycle"
        );
        assert!(
            !source.contains("delivery_index.insert(")
                && !source.contains("delivery_index.contains("),
            "{relative} must not reimplement delivery indexing"
        );
    }
}

#[test]
fn settlement_adapters_share_one_object_safe_metadata_contract() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-infra/src/settlement/adapter.rs"))
        .expect("Settlement adapter contract owner");
    assert!(owner.contains("pub struct SettlementAdapterContract"));
    assert!(owner.contains("fn contract(&self) -> SettlementAdapterContract"));

    for relative in [
        "crates/trading-runtime/src/app/alpha_context_settlement.rs",
        "crates/trading-runtime/src/app/cross_market_probability_settlement.rs",
        "crates/trading-runtime/src/app/microstructure_settlement.rs",
        "crates/trading-runtime/src/app/paper_settlement.rs",
        "crates/trading-runtime/src/app/poly_two_leg_settlement.rs",
        "crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs",
        "crates/trading-runtime/src/crowd_entry/settlement/monte_carlo_runtime.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Settlement adapter");
        assert!(source.contains("fn contract(&self) -> SettlementAdapterContract"));
        assert!(!source.contains("fn lane(&self) -> SettlementLane"));
        assert!(!source.contains("fn adapter_version(&self) -> &'static str"));
        assert!(!source.contains("fn result_version(&self) -> &'static str"));
    }
}

#[test]
fn settlement_adapters_use_contextual_stored_json_decoders() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-infra/src/settlement/adapter.rs"))
        .expect("Settlement adapter owner");
    assert!(owner.contains("pub fn resolve_typed_payload"));
    for relative in [
        "crates/trading-runtime/src/app/alpha_context_settlement.rs",
        "crates/trading-runtime/src/app/cross_market_probability_settlement.rs",
        "crates/trading-runtime/src/app/microstructure_settlement.rs",
        "crates/trading-runtime/src/app/paper_settlement.rs",
        "crates/trading-runtime/src/app/poly_two_leg_settlement.rs",
        "crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Settlement adapter");
        assert!(source.contains("resolve_typed_payload("));
        assert!(!source.contains(".decode_payload("));
        assert!(source.contains(".decode_result("));
        assert!(!source.contains("serde_json::from_value(result.result_json.clone())"));
    }
    let crowd = fs::read_to_string(
        root.join("crates/trading-runtime/src/crowd_entry/settlement/monte_carlo_runtime.rs"),
    )
    .expect("Crowd Entry Settlement adapters");
    assert_eq!(crowd.matches("resolve_typed_payload(").count(), 2);
    assert_eq!(crowd.matches(".decode_payload(").count(), 2);
    assert!(crowd.contains(".decode_result("));
    assert!(!crowd.contains("serde_json::from_value(result.result_json.clone())"));
}

#[test]
fn managed_csv_owns_row_width_validation_for_all_settlement_lanes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-infra/src/storage/managed_csv.rs"))
        .expect("managed CSV owner");
    assert!(owner.contains("fn validate_csv_row_width"));
    assert!(owner.contains("validate_csv_row_width(header, fields)?"));

    for relative in [
        "crates/trading-runtime/src/app/alpha_context_settlement.rs",
        "crates/trading-runtime/src/app/cross_market_probability_settlement.rs",
        "crates/trading-runtime/src/app/microstructure_settlement.rs",
        "crates/trading-runtime/src/app/poly_two_leg_settlement.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Settlement CSV lane");
        assert!(
            !source.contains("split(',').count()"),
            "{relative} must not reimplement CSV row-width policy"
        );
    }
}

#[test]
fn app_production_owners_do_not_retain_test_only_liquidity_predicates() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = fs::read_to_string(root.join("crates/trading-runtime/src/app/mod.rs"))
        .expect("App production owner");
    let readiness =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/liquidity_readiness.rs"))
            .expect("Liquidity readiness production owner");
    let helpers = fs::read_to_string(root.join("crates/trading-runtime/src/app/tests/helpers.rs"))
        .expect("App test helpers");

    for helper in [
        "fn liquidity_snapshot_can_feed_strategy(",
        "fn high_confidence_snapshot_can_feed_strategy(",
    ] {
        assert!(helpers.contains(helper), "missing test helper: {helper}");
        assert!(!app.contains(helper), "{helper} remains in App owner");
        assert!(
            !readiness.contains(helper),
            "{helper} remains in readiness owner"
        );
    }
    for retired in [
        "fn apply_candidate_liquidity_snapshot_to_decision(",
        "fn enforce_grade_and_kline_execution_gates(",
        "fn market_structure_conflicts_with_35k(",
        "fn append_missing_data_reason(",
        "fn mark_waiting_for_strategy_data(",
    ] {
        assert!(!app.contains(retired), "retired helper returned: {retired}");
        assert!(
            !readiness.contains(retired),
            "retired helper returned: {retired}"
        );
    }
}

#[test]
fn legacy_scan_formatter_is_owned_by_the_display_test_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        fs::read_to_string(root.join("crates/trading-runtime/src/app/display/scan_reasons.rs"))
            .expect("App display scan-reason owner");
    let production = source
        .split("#[cfg(test)]\npub(in crate::app) mod tests")
        .next()
        .expect("display production section");
    assert!(!production.contains("fn format_legacy_scan_decision_cn("));
    assert!(source.contains("pub(in crate::app) fn format_legacy_scan_decision_cn("));
}

#[test]
fn crowd_entry_platt_fit_is_owned_by_the_shared_probability_kernel() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let owner = fs::read_to_string(root.join("crates/trading-core/src/probability_metrics.rs"))
        .expect("Probability metric owner");
    assert!(owner.contains("pub fn fit_compatible_platt("));
    assert!(owner.contains("pub fn apply_compatible_platt("));

    for relative in [
        "crates/trading-runtime/src/crowd_entry/calibration.rs",
        "crates/trading-research/src/crowd_entry_joint_path/calibration.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("Platt fit consumer");
        assert!(source.contains("fit_compatible_platt("), "{relative}");
        assert!(!source.contains("hessian_cross +="), "{relative}");
        assert!(!source.contains("delta_intercept ="), "{relative}");
    }
}

#[test]
fn research_csv_consumers_use_the_infra_parser() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/ten_minute_m2/dataset.rs",
        "crates/trading-research/src/ten_minute_path_risk/dataset.rs",
        "crates/trading-research/src/crowd_entry_joint_path/dataset.rs",
        "crates/trading-research/src/command_dispatch/crowd_entry_joint_path.rs",
        "crates/trading-research/src/microstructure_edge/input.rs",
        "crates/trading-research/src/risk_report.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("research CSV consumer");
        assert!(
            !source.contains("chars.peek() == Some(&'\"')"),
            "{relative} retains a private CSV parser"
        );
        assert!(
            source.contains("trading_infra::storage::csv::parse_line"),
            "{relative} must delegate CSV parsing to Infra"
        );
    }
}

#[test]
fn m6a_large_production_files_are_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/microstructure_edge.rs",
        "crates/trading-infra/src/settlement/store.rs",
        "crates/trading-runtime/src/app/polymarket_context.rs",
        "crates/trading-infra/src/depth_compact_archive.rs",
        "crates/trading-runtime/src/liquidity_display.rs",
        "crates/trading-research/src/microstructure_edge/formatting.rs",
        "crates/trading-research/src/microstructure_edge/input.rs",
        "crates/trading-research/src/microstructure_edge/lifecycle.rs",
        "crates/trading-infra/src/settlement/store/operations.rs",
        "crates/trading-runtime/src/app/polymarket_context/context_rows.rs",
        "crates/trading-runtime/src/app/polymarket_context/features.rs",
        "crates/trading-runtime/src/app/polymarket_context/terminal.rs",
        "crates/trading-infra/src/depth_compact_archive/accumulator.rs",
        "crates/trading-infra/src/depth_compact_archive/writer.rs",
        "crates/trading-runtime/src/liquidity_display/flows.rs",
        "crates/trading-runtime/src/liquidity_display/levels.rs",
        "crates/trading-runtime/src/liquidity_display/structures.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-A production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-A limit is 800"
        );
    }
}

#[test]
fn m6b_runtime_and_research_orchestrators_stay_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/command_cli.rs",
        "crates/trading-research/src/command_cli/subcommands.rs",
        "crates/trading-runtime/src/app/display.rs",
        "crates/trading-runtime/src/app/display/market_context.rs",
        "crates/trading-runtime/src/app/display/scan_reasons.rs",
        "crates/trading-runtime/src/liquidity_monitor.rs",
        "crates/trading-runtime/src/liquidity_monitor/volume_profile.rs",
        "crates/trading-runtime/src/app/polymarket_probability.rs",
        "crates/trading-runtime/src/app/polymarket_probability/collector.rs",
        "crates/trading-research/src/ten_minute_m2/future_oos.rs",
        "crates/trading-research/src/ten_minute_m2/future_oos/report.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-B production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-B limit is 800"
        );
    }
}

#[test]
fn m6c_research_state_and_report_modules_stay_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/poly_two_leg_report.rs",
        "crates/trading-research/src/poly_two_leg_report/loader.rs",
        "crates/trading-research/src/poly_two_leg_report/metrics.rs",
        "crates/trading-research/src/ten_minute_candidates/state.rs",
        "crates/trading-research/src/ten_minute_candidates/state/storage.rs",
        "crates/trading-research/src/ten_minute_candidates/state/update.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-C production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-C limit is 800"
        );
    }
}

#[test]
fn m6d_runtime_probability_modules_stay_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/crowd_entry/runtime_probability.rs",
        "crates/trading-runtime/src/crowd_entry/runtime_probability/joint_path_runtime.rs",
        "crates/trading-runtime/src/app/cross_market_probability.rs",
        "crates/trading-runtime/src/app/cross_market_probability/support.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-D production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-D limit is 800"
        );
    }
}

#[test]
fn m6e_ten_minute_pricing_modules_stay_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/ten_minute_pricing.rs",
        "crates/trading-research/src/ten_minute_pricing/loader.rs",
        "crates/trading-research/src/ten_minute_pricing/analytics.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-E production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-E limit is 800"
        );
    }
}

#[test]
fn m6f_path_risk_training_modules_stay_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/ten_minute_path_risk/training.rs",
        "crates/trading-research/src/ten_minute_path_risk/training/fit.rs",
        "crates/trading-research/src/ten_minute_path_risk/structural_sweep.rs",
        "crates/trading-research/src/ten_minute_path_risk/structural_sweep/features.rs",
        "crates/trading-research/src/ten_minute_path_risk/structural_sweep/persistence.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-F production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-F limit is 800"
        );
    }
}

#[test]
fn m6g_cross_market_probability_modules_stay_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/alpha/cross_market_probability.rs",
        "crates/trading-runtime/src/alpha/cross_market_probability/consensus.rs",
        "crates/trading-runtime/src/alpha/cross_market_probability/fair.rs",
        "crates/trading-runtime/src/alpha/cross_market_probability/fused.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-G production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-G limit is 800"
        );
    }
}

#[test]
fn m6h_m0_probability_modules_stay_below_the_module_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-research/src/ten_minute_m0_probability.rs",
        "crates/trading-research/src/ten_minute_m0_probability/dataset.rs",
        "crates/trading-research/src/ten_minute_m0_probability/fitting.rs",
        "crates/trading-research/src/ten_minute_m0_probability/feature_specs.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m/dataset.rs",
        "crates/trading-research/src/ten_minute_m0_lead5m/training.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("M6-H production module");
        let lines = production_line_count(&source);
        assert!(
            lines <= 800,
            "{relative} has {lines} production lines; M6-H limit is 800"
        );
    }
}

#[test]
fn runtime_csv_collectors_share_scalar_wire_formatters() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in [
        "crates/trading-runtime/src/app/poly_two_leg_samples.rs",
        "crates/trading-runtime/src/app/ten_minute_pricing.rs",
        "crates/trading-runtime/src/app/ten_minute_m0_probability.rs",
        "crates/trading-runtime/src/app/alpha_context_samples.rs",
        "crates/trading-runtime/src/app/alpha_event_tape/csv.rs",
        "crates/trading-runtime/src/app/microstructure_samples.rs",
        "crates/trading-runtime/src/app/cross_market_probability/support.rs",
    ] {
        let source = fs::read_to_string(root.join(relative)).expect("runtime CSV collector");
        assert!(
            !source.contains("fn optional_f64(")
                && !source.contains("fn optional_i64(")
                && !source.contains("fn format_optional("),
            "{relative} reintroduced a local CSV scalar formatter"
        );
    }
}
