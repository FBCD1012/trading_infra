use super::*;
#[derive(Debug, Subcommand)]
pub enum TenMinuteM2Command {
    Dataset {
        #[arg(long)]
        markouts: PathBuf,
        #[arg(long)]
        microstructure: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[arg(long, default_value_t = 5_000)]
        max_markout_lag_ms: i64,
        #[arg(long, default_value_t = 2_000)]
        max_snapshot_age_ms: i64,
    },
    Train {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 120)]
        min_events: usize,
        #[arg(long, default_value_t = 7_341_991)]
        seed: u64,
    },
    PretrainReconstructed {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 7_341_991)]
        seed: u64,
    },
    RebuildProbability {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        current_models_dir: PathBuf,
        #[arg(long)]
        transfer_ledger: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
    },
    Validate {
        #[arg(long)]
        model: PathBuf,
    },
    Status {
        #[arg(long)]
        output_dir: PathBuf,
    },
    Oos {
        #[command(subcommand)]
        command: TenMinuteM2OosCommand,
    },
    Shadow {
        #[command(subcommand)]
        command: TenMinuteM2ShadowCommand,
    },
    CalibrateV3 {
        #[command(subcommand)]
        command: TenMinuteM3V3Command,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinuteM4Command {
    Oos {
        #[command(subcommand)]
        command: TenMinuteM4OosCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinuteM4OosCommand {
    Init {
        #[arg(long)]
        source_dir: PathBuf,
        #[arg(long)]
        model: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
    },
    Update {
        #[arg(long)]
        output_dir: PathBuf,
    },
    Status {
        #[arg(long)]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinuteM2OosCommand {
    Init {
        #[arg(long)]
        markouts: PathBuf,
        #[arg(long)]
        microstructure: PathBuf,
        #[arg(long)]
        models_dir: PathBuf,
        #[arg(
            long = "candidate",
            default_values = [
                "m2_z_only.v2",
                "m2_z_momentum.v2",
                "m3_distance_shadow.v2"
            ]
        )]
        candidates: Vec<String>,
        #[arg(long)]
        output_dir: PathBuf,
    },
    Update {
        #[arg(long)]
        output_dir: PathBuf,
    },
    Status {
        #[arg(long)]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinuteM2ShadowCommand {
    Update {
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long, default_value = "logs/ten_minute_pricing_samples_v4.csv")]
        samples: PathBuf,
    },
    Status {
        #[arg(long)]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinuteM3V3Command {
    #[command(name = "fit-v3-1")]
    FitV31 {
        #[arg(long)]
        source_v2_dir: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long)]
        cutoff_ms: i64,
        #[arg(long, default_value_t = 300)]
        min_events: usize,
        #[arg(long, default_value_t = 240)]
        outer_initial_training_events: usize,
        #[arg(long, default_value_t = 40)]
        outer_fold_events: usize,
        #[arg(long, default_value_t = 120)]
        inner_initial_training_events: usize,
        #[arg(long, default_value_t = 40)]
        inner_fold_events: usize,
    },
    Fit {
        #[arg(long)]
        source_v2_dir: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long)]
        cutoff_ms: i64,
        #[arg(long, default_value_t = 120)]
        min_events: usize,
        #[arg(long, default_value_t = 80)]
        min_training_events: usize,
        #[arg(long, default_value_t = 40)]
        fold_events: usize,
    },
    Init {
        #[arg(long)]
        candidate_dir: PathBuf,
        #[arg(long)]
        source_v2_dir: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
    },
    Update {
        #[arg(long)]
        output_dir: PathBuf,
    },
    Status {
        #[arg(long)]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinutePathRiskCommand {
    PretrainV2Volatility {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        v1_artifact: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 1_200)]
        scale_iterations: usize,
        #[arg(long, default_value_t = 60)]
        quantile_iterations: usize,
        #[arg(long, default_value_t = 6)]
        embargo_windows: usize,
        #[arg(long, default_value_t = 32)]
        minimum_leaf_rows: usize,
    },
    PretrainReconstructed {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 2_000)]
        min_windows_per_phase: usize,
        #[arg(long, default_value_t = 600)]
        optimization_iterations: usize,
        #[arg(long, default_value_t = 6)]
        embargo_windows: usize,
    },
    Train {
        #[arg(long, default_value = "logs/ten_minute_pricing_markouts_v4.csv")]
        markouts: PathBuf,
        #[arg(long, default_value = "logs/microstructure_state_samples_v4.csv")]
        microstructure: PathBuf,
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_v1"
        )]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 240)]
        min_windows_per_phase: usize,
        #[arg(long, default_value_t = 1_200)]
        optimization_iterations: usize,
        #[arg(long, default_value_t = 15_000)]
        max_path_gap_ms: i64,
        #[arg(long, default_value_t = 2_000)]
        max_snapshot_age_ms: i64,
    },
    L2Sweep {
        #[arg(long, default_value = "logs/ten_minute_pricing_markouts_v4.csv")]
        markouts: PathBuf,
        #[arg(long, default_value = "logs/microstructure_state_samples_v4.csv")]
        microstructure: PathBuf,
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_l2_sweep_v1"
        )]
        output_dir: PathBuf,
        #[arg(long, value_delimiter = ',', default_value = "0.1,0.3,1.0,3.0")]
        l2: Vec<f64>,
        #[arg(long, default_value_t = 220)]
        min_windows_per_phase: usize,
        #[arg(long, default_value_t = 1_200)]
        optimization_iterations: usize,
        #[arg(long, default_value_t = 15_000)]
        max_path_gap_ms: i64,
        #[arg(long, default_value_t = 2_000)]
        max_snapshot_age_ms: i64,
    },
    StructuralSweep {
        #[arg(long, default_value = "logs/ten_minute_pricing_markouts_v4.csv")]
        markouts: PathBuf,
        #[arg(long, default_value = "logs/microstructure_state_samples_v4.csv")]
        microstructure: PathBuf,
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_structural_sweep_v1"
        )]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 220)]
        min_training_windows: usize,
        #[arg(long, default_value_t = 3)]
        requested_folds: usize,
        #[arg(long, default_value_t = 1_200)]
        optimization_iterations: usize,
        #[arg(long, default_value_t = 0.1)]
        l2: f64,
        #[arg(long, default_value_t = 0.01)]
        min_aggregate_improvement: f64,
        #[arg(long, default_value_t = 0.08)]
        max_coverage_error: f64,
        #[arg(long, default_value_t = 15_000)]
        max_path_gap_ms: i64,
        #[arg(long, default_value_t = 2_000)]
        max_snapshot_age_ms: i64,
    },
    CalibrateShape {
        #[arg(long, default_value = "logs/ten_minute_pricing_markouts_v4.csv")]
        markouts: PathBuf,
        #[arg(long, default_value = "logs/microstructure_state_samples_v4.csv")]
        microstructure: PathBuf,
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_shape_calibration_v1"
        )]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 220)]
        min_training_windows: usize,
        #[arg(long, default_value_t = 3)]
        requested_folds: usize,
        #[arg(long, default_value_t = 1)]
        outer_embargo_windows: usize,
        #[arg(long, default_value_t = 0.20)]
        calibration_fraction: f64,
        #[arg(long, default_value_t = 40)]
        min_calibration_windows: usize,
        #[arg(long, default_value_t = 1)]
        calibration_embargo_windows: usize,
        #[arg(long, default_value_t = 1_200)]
        optimization_iterations: usize,
        #[arg(long, default_value_t = 0.1)]
        l2: f64,
        #[arg(long, default_value_t = 0.01)]
        min_aggregate_improvement: f64,
        #[arg(long, default_value_t = 0.08)]
        max_coverage_error: f64,
        #[arg(long, default_value_t = 0.005)]
        max_raw_regression: f64,
        #[arg(long, default_value_t = 15_000)]
        max_path_gap_ms: i64,
        #[arg(long, default_value_t = 2_000)]
        max_snapshot_age_ms: i64,
    },
    Status {
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_v1/path_risk_v1.json"
        )]
        artifact: PathBuf,
    },
    Oos {
        #[command(subcommand)]
        command: TenMinutePathRiskOosCommand,
    },
    OosV2 {
        #[command(subcommand)]
        command: TenMinutePathRiskV2OosCommand,
    },
    /// Raw-only P50/P80/P95; isolated Future OOS with no post-calibration.
    OosRawV2 {
        #[command(subcommand)]
        command: TenMinutePathRiskRawV2OosCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinutePathRiskRawV2OosCommand {
    Init {
        #[arg(long)]
        candidate_dir: PathBuf,
        #[arg(long, default_value = "logs/path_risk_v2_feature_tape_v1.csv")]
        feature_tape: PathBuf,
        #[arg(long, default_value = "logs/path_risk_v2_settlement_tape_v1.csv")]
        settlement_tape: PathBuf,
        #[arg(long, default_value = "logs/ten_minute_path_risk_v2_raw_future_oos_v2")]
        output_dir: PathBuf,
    },
    Update {
        #[arg(long, default_value = "logs/ten_minute_path_risk_v2_raw_future_oos_v2")]
        output_dir: PathBuf,
    },
    Status {
        #[arg(long, default_value = "logs/ten_minute_path_risk_v2_raw_future_oos_v2")]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinutePathRiskV2OosCommand {
    Init {
        #[arg(long)]
        candidate_dir: PathBuf,
        #[arg(long, default_value = "logs/path_risk_v2_feature_tape_v1.csv")]
        feature_tape: PathBuf,
        #[arg(long, default_value = "logs/path_risk_v2_settlement_tape_v1.csv")]
        settlement_tape: PathBuf,
        #[arg(long, default_value = "logs/ten_minute_path_risk_v2_future_oos_v1")]
        output_dir: PathBuf,
    },
    Update {
        #[arg(long, default_value = "logs/ten_minute_path_risk_v2_future_oos_v1")]
        output_dir: PathBuf,
    },
    Status {
        #[arg(long, default_value = "logs/ten_minute_path_risk_v2_future_oos_v1")]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinutePathRiskOosCommand {
    Init {
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_v1/path_risk_v1.json"
        )]
        artifact: PathBuf,
        #[arg(long, default_value = "logs/ten_minute_pricing_samples_v4.csv")]
        samples: PathBuf,
        #[arg(long, default_value = "logs/ten_minute_pricing_markouts_v4.csv")]
        markouts: PathBuf,
        #[arg(long, default_value = "logs/microstructure_state_samples_v4.csv")]
        microstructure: PathBuf,
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_oos_v1"
        )]
        output_dir: PathBuf,
    },
    InitStructural {
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_structural_sweep_v2/path_shape/path_risk_structural_v1.json"
        )]
        candidate: PathBuf,
        #[arg(long, default_value = "logs/ten_minute_pricing_samples_v4.csv")]
        samples: PathBuf,
        #[arg(long, default_value = "logs/ten_minute_pricing_markouts_v4.csv")]
        markouts: PathBuf,
        #[arg(long, default_value = "logs/microstructure_state_samples_v4.csv")]
        microstructure: PathBuf,
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_shape_oos_v1"
        )]
        output_dir: PathBuf,
    },
    Update {
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_oos_v1"
        )]
        output_dir: PathBuf,
    },
    Status {
        #[arg(
            long,
            default_value = "artifacts/research_runs/ten_minute_path_risk_oos_v1"
        )]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum CrowdEntryJointPathCommand {
    Build {
        #[arg(long)]
        states: PathBuf,
        #[arg(long)]
        markouts: PathBuf,
        #[arg(long)]
        v5_samples: PathBuf,
        #[arg(long)]
        candidate_artifact: PathBuf,
        #[arg(long)]
        promoted_artifact: PathBuf,
        #[arg(long)]
        report: PathBuf,
        #[arg(long, default_value_t = 20_000)]
        paths: usize,
    },
    Validate {
        #[arg(long)]
        artifact: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TenMinuteM0Lead5mOosCommand {
    Init {
        #[arg(long)]
        reference_dataset_dir: PathBuf,
        #[arg(long)]
        poly_markouts: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long)]
        freeze_at_ms: Option<i64>,
        #[arg(long, default_value_t = 0.10)]
        max_spread: f64,
    },
    Update {
        #[arg(long)]
        poly_markouts: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
    },
    Status {
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long)]
        watch: bool,
        #[arg(long, default_value_t = 1_000)]
        interval_ms: u64,
    },
}

#[derive(Debug, Subcommand)]
pub enum ArchiveGenerationCommand {
    Plan {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long, default_value = "config.yaml")]
        config: PathBuf,
        #[arg(long, default_value = "artifacts/runtime_resets/fresh_research")]
        archive_root: PathBuf,
        #[arg(long)]
        run_id: Option<String>,
    },
    Run {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long, default_value = "config.yaml")]
        config: PathBuf,
        #[arg(long, default_value = "artifacts/runtime_resets/fresh_research")]
        archive_root: PathBuf,
        #[arg(long)]
        run_id: Option<String>,
        #[arg(long)]
        start_after: bool,
    },
    Verify {
        #[arg(long)]
        archive: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum GovernanceCommand {
    Evaluate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        paper_csv: Option<PathBuf>,
        #[arg(long)]
        min_samples: Option<usize>,
        #[arg(long)]
        min_win_rate: Option<f64>,
        #[arg(long)]
        min_expectancy_r: Option<f64>,
        #[arg(long)]
        max_losing_streak: Option<usize>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SloCommand {
    Report {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        feed: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum ReplayCommand {
    Verify {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        decision_receive_time_ms: i64,
    },
}

#[derive(Debug, Subcommand)]
pub enum RulesetCommand {
    Validate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, default_value_t = 50)]
        min_samples: usize,
        #[arg(long, default_value_t = 0.65)]
        min_win_rate: f64,
        #[arg(long, default_value = ".cache/backtest")]
        cache_dir: PathBuf,
        #[arg(long)]
        refresh_cache: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum LiquidityOutputMode {
    Text,
    Json,
    JsonStream,
    LatencyJsonStream,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum EntryModeArg {
    ScanClose,
    StructureEntry,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum FusionDatasetArg {
    Auto,
    Calibration,
    FutureValidation,
}

impl From<EntryModeArg> for BacktestEntryMode {
    fn from(value: EntryModeArg) -> Self {
        match value {
            EntryModeArg::ScanClose => BacktestEntryMode::ScanClose,
            EntryModeArg::StructureEntry => BacktestEntryMode::StructureEntry,
        }
    }
}
