use clap::{Parser, Subcommand, ValueEnum};
use std::{net::SocketAddr, path::PathBuf};
use trading_system::backtest::BacktestEntryMode;

#[derive(Debug, Parser)]
#[command(name = "trading_system")]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) command: Command,
}

#[derive(Debug, Subcommand)]
pub(super) enum Command {
    CrowdEntryForecast {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
        liquidity_url: String,
        #[arg(long, default_value = "logs/crowd_entry_forecast")]
        output_dir: PathBuf,
    },
    CrowdEntryJointPath {
        #[command(subcommand)]
        command: CrowdEntryJointPathCommand,
    },
    CrowdEntryDualShadow {
        #[command(subcommand)]
        command: CrowdEntryDualShadowCommand,
    },
    ArchiveGeneration {
        #[command(subcommand)]
        command: ArchiveGenerationCommand,
    },
    Run {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, alias = "liquidity-url")]
        liquidity_snapshot_url: Option<String>,
        #[arg(long)]
        quiet_startup: bool,
    },
    Liquidity {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        watch: bool,
        #[arg(long, value_enum, default_value_t = LiquidityOutputMode::Text)]
        output: LiquidityOutputMode,
        #[arg(long)]
        interval_secs: Option<u64>,
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
    },
    LiquidityServe {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: SocketAddr,
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
    },
    PolymarketProbability {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long = "asset-id")]
        asset_ids: Vec<String>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    CrossMarketProbabilityReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
    },
    TenMinutePricingReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0.7)]
        train_fraction: f64,
        #[arg(long, default_value_t = 10)]
        ece_bins: usize,
        #[arg(long, default_value_t = 2_000)]
        bootstrap_iterations: usize,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    TenMinuteM2 {
        #[command(subcommand)]
        command: TenMinuteM2Command,
    },
    TenMinuteM4 {
        #[command(subcommand)]
        command: TenMinuteM4Command,
    },
    TenMinutePathRisk {
        #[command(subcommand)]
        command: TenMinutePathRiskCommand,
    },
    TenMinuteM0Train {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, conflicts_with = "dataset_dir")]
        path: Option<PathBuf>,
        #[arg(long, conflicts_with = "path")]
        dataset_dir: Option<PathBuf>,
        #[arg(long)]
        internal_model: Option<PathBuf>,
        #[arg(long)]
        poly_model: Option<PathBuf>,
        #[arg(long)]
        validation_state: Option<PathBuf>,
        #[arg(
            long,
            requires_all = ["dataset_dir", "lead5m_model", "lead5m_audit"]
        )]
        lead5m_dataset_dir: Option<PathBuf>,
        #[arg(long, requires = "lead5m_dataset_dir")]
        lead5m_model: Option<PathBuf>,
        #[arg(long, requires = "lead5m_dataset_dir")]
        lead5m_audit: Option<PathBuf>,
    },
    TenMinuteM0BuildDataset {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        settlement_db: Option<PathBuf>,
        #[arg(long)]
        markouts: Option<PathBuf>,
        #[arg(long)]
        microstructure_samples: Option<PathBuf>,
        #[arg(long)]
        depth_behavior: Option<PathBuf>,
        #[arg(long)]
        depth_delta: Option<PathBuf>,
        #[arg(long)]
        depth_compact_root: Option<PathBuf>,
        #[arg(long)]
        output_dir: Option<PathBuf>,
        #[arg(long)]
        dataset_id: Option<String>,
        #[arg(long)]
        cutoff_ms: Option<i64>,
    },
    TenMinuteM0BuildLead5mDataset {
        #[arg(long)]
        core_dataset_dir: PathBuf,
        #[arg(long)]
        poly_markouts: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long)]
        dataset_id: String,
        #[arg(long, default_value_t = 10_000)]
        max_capture_delay_ms: i64,
        #[arg(long, default_value_t = 2_000)]
        max_quote_age_ms: i64,
    },
    TenMinuteM0Lead5mOos {
        #[command(subcommand)]
        command: TenMinuteM0Lead5mOosCommand,
    },
    TenMinuteM0Probability {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        once: bool,
        #[arg(long, default_value_t = 1_000)]
        interval_ms: u64,
    },
    PolyTwoLegReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0.7)]
        train_fraction: f64,
        #[arg(long, default_value_t = 10)]
        ece_bins: usize,
        #[arg(long, default_value_t = 2_000)]
        bootstrap_iterations: usize,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    CrossMarketFusionUpdate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, value_enum)]
        dataset: FusionDatasetArg,
        #[arg(long)]
        window_id: String,
        #[arg(long)]
        window_start_ms: i64,
        #[arg(long)]
        window_end_ms: i64,
        #[arg(long)]
        finalized_at_ms: i64,
        #[arg(long)]
        state_path: Option<PathBuf>,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    TenMinuteCandidateUpdate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        window_id: String,
        #[arg(long)]
        window_start_ms: i64,
        #[arg(long)]
        window_end_ms: i64,
        #[arg(long)]
        finalized_at_ms: i64,
        #[arg(long)]
        state_path: Option<PathBuf>,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    Backtest {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, value_delimiter = ',', default_value = "1,3,5,10")]
        horizons: Vec<usize>,
        #[arg(long, value_enum, default_value_t = EntryModeArg::ScanClose)]
        entry_mode: EntryModeArg,
    },
    Optimize {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value_t = 1000)]
        limit: usize,
        #[arg(long, default_value_t = 10)]
        min_samples: usize,
        #[arg(long, default_value_t = 0.56)]
        min_win_rate: f64,
    },
    Ruleset {
        #[command(subcommand)]
        command: RulesetCommand,
    },
    RiskReport {
        #[arg(long, default_value = "paper")]
        source: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, default_value = "config.yaml")]
        config: String,
    },
    Governance {
        #[command(subcommand)]
        command: GovernanceCommand,
    },
    Slo {
        #[command(subcommand)]
        command: SloCommand,
    },
    Replay {
        #[command(subcommand)]
        command: ReplayCommand,
    },
    OpsReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        paper_csv: Option<PathBuf>,
        #[arg(long)]
        slo_dir: Option<PathBuf>,
    },
    SettlementTrace {
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    SettlementCheck {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Offline Settlement retention/index maintenance. Stop live services first.
    SettlementMaintain {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long, default_value_t = 7)]
        retention_days: u64,
        #[arg(long, default_value_t = 1_000)]
        batch_size: u64,
        #[arg(long)]
        compact: bool,
    },
    DailyReport {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        paper_csv: Option<PathBuf>,
        #[arg(long)]
        slo_dir: Option<PathBuf>,
        #[arg(long)]
        pending_json: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    MicrostructureEdge {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        research_action: Option<String>,
        #[arg(long, default_value_t = 50)]
        min_samples: usize,
        #[arg(long, default_value_t = 15)]
        cluster_gap_sec: u64,
        #[arg(long, default_value_t = 20)]
        top: usize,
        #[arg(long)]
        recent_hours: Option<u64>,
        #[arg(long)]
        window_hours: Option<u64>,
        #[arg(long)]
        train_fraction: Option<f64>,
        #[arg(long)]
        schedule_seed: Option<u64>,
        #[arg(long)]
        slot_start_ms: Option<i64>,
        #[arg(long)]
        random_offset_minutes: Option<u64>,
        #[arg(long)]
        window_start_ms: Option<i64>,
        #[arg(long)]
        window_end_ms: Option<i64>,
        #[arg(long, default_value_t = 600)]
        settlement_delay_sec: u64,
        #[arg(long)]
        finalized_at_ms: Option<i64>,
        #[arg(long)]
        include_low_quality: bool,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    MicrostructureAsofReversal {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value = "30,60,180,600")]
        horizons_sec: String,
        #[arg(long, default_value_t = 20)]
        min_samples: usize,
        #[arg(long, default_value_t = 20)]
        min_baseline_samples: usize,
        #[arg(long, default_value_t = 15)]
        cluster_gap_sec: u64,
        #[arg(long, default_value_t = 72)]
        history_hours: u64,
        #[arg(long)]
        window_start_ms: Option<i64>,
        #[arg(long)]
        window_end_ms: Option<i64>,
        #[arg(long, default_value_t = 5_000)]
        max_markout_lag_ms: i64,
        #[arg(long)]
        include_low_quality: bool,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    MicrostructureFreezeUpdate {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        window_id: String,
        #[arg(long)]
        window_start_ms: i64,
        #[arg(long)]
        window_end_ms: i64,
        #[arg(long, default_value_t = 600)]
        settlement_delay_sec: u64,
        #[arg(long)]
        finalized_at_ms: i64,
        #[arg(long, default_value_t = 15)]
        cluster_gap_sec: u64,
        #[arg(long)]
        include_low_quality: bool,
        #[arg(long)]
        state_path: Option<PathBuf>,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    ThreeStateBacktest {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long, default_value = "logs/microstructure_state_samples_v4.csv")]
        state_path: PathBuf,
        #[arg(long, default_value = "logs/microstructure_markouts_v4.csv")]
        markout_path: PathBuf,
        #[arg(long)]
        include_legacy: bool,
        #[arg(long, default_value_t = 0.7)]
        train_fraction: f64,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
    AlphaContextEdge {
        #[arg(long, default_value = "config.yaml")]
        config: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 600)]
        cluster_gap_sec: u64,
        #[arg(long, default_value_t = 10)]
        min_samples: usize,
        #[arg(long, default_value_t = 30)]
        top: usize,
        #[arg(long)]
        recent_hours: Option<u64>,
        #[arg(long)]
        window_start_ms: Option<i64>,
        #[arg(long)]
        window_end_ms: Option<i64>,
        #[arg(long)]
        generation_id: Option<String>,
        #[arg(long)]
        finalized_at_ms: Option<i64>,
        #[arg(long)]
        selected_only: bool,
        #[arg(long)]
        execution_allowed_only: bool,
        #[arg(long)]
        skip_empty_output: bool,
        #[arg(long)]
        output_json: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum TenMinuteM2Command {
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
pub(super) enum TenMinuteM4Command {
    Oos {
        #[command(subcommand)]
        command: TenMinuteM4OosCommand,
    },
    Recover {
        #[arg(long)]
        markouts: PathBuf,
        #[arg(long, required = true)]
        microstructure: Vec<PathBuf>,
        #[arg(long)]
        future_oos_events: PathBuf,
        #[arg(long)]
        m2_models_dir: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
    },
    RecoveryStatus {
        #[arg(long)]
        output_dir: PathBuf,
    },
    TrainRecovered {
        #[arg(long)]
        recovery_dir: PathBuf,
        #[arg(long, default_value_t = 120)]
        holdout_events: usize,
    },
    TrainDualHead {
        #[arg(long)]
        recovery_dir: PathBuf,
        #[arg(long, default_value_t = 120)]
        holdout_events: usize,
    },
    DualHeadStatus {
        #[arg(long)]
        output_dir: PathBuf,
    },
    Train {
        #[arg(long)]
        markouts: PathBuf,
        #[arg(long)]
        microstructure: PathBuf,
        #[arg(long)]
        m2_models_dir: PathBuf,
        #[arg(long)]
        v3_candidate: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 120)]
        holdout_events: usize,
    },
    Status {
        #[arg(long)]
        output_dir: PathBuf,
    },
    PhaseStructure {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
    },
    PhaseStructureStatus {
        #[arg(long)]
        output_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum TenMinuteM4OosCommand {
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
pub(super) enum TenMinuteM2OosCommand {
    Init {
        #[arg(long)]
        markouts: PathBuf,
        #[arg(long)]
        microstructure: PathBuf,
        #[arg(long)]
        models_dir: PathBuf,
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
pub(super) enum TenMinuteM2ShadowCommand {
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
pub(super) enum TenMinuteM3V3Command {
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
pub(super) enum TenMinutePathRiskCommand {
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
}

#[derive(Debug, Subcommand)]
pub(super) enum TenMinutePathRiskOosCommand {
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
pub(super) enum CrowdEntryJointPathCommand {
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
pub(super) enum TenMinuteM0Lead5mOosCommand {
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
pub(super) enum CrowdEntryDualShadowCommand {
    Report {
        #[arg(long, default_value = "logs/crowd_entry_forecast")]
        input_dir: PathBuf,
        #[arg(
            long,
            default_value = "artifacts/crowd_entry/dual_shadow_health_v1.json"
        )]
        output: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum ArchiveGenerationCommand {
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
pub(super) enum GovernanceCommand {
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
pub(super) enum SloCommand {
    Report {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        feed: String,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum ReplayCommand {
    Verify {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        decision_receive_time_ms: i64,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum RulesetCommand {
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
pub(super) enum LiquidityOutputMode {
    Text,
    Json,
    JsonStream,
    LatencyJsonStream,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub(super) enum EntryModeArg {
    ScanClose,
    StructureEntry,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub(super) enum FusionDatasetArg {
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
