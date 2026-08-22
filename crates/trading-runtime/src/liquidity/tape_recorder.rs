pub use trading_infra::depth_tape_recorder::*;

use std::path::PathBuf;

use crate::config::Config;

pub fn config_from_config(config: &Config) -> DepthTapeRecorderConfig {
    DepthTapeRecorderConfig {
        depth_path: PathBuf::from(&config.alert.depth_delta_tape_csv_path),
        behavior_path: PathBuf::from(&config.alert.depth_behavior_windows_csv_path),
        slo_dir: PathBuf::from(&config.slo.artifacts_dir),
        queue_capacity: DEFAULT_DEPTH_TAPE_QUEUE_CAPACITY,
        compact: config
            .microstructure_samples
            .depth_compact_archive_enabled
            .then(|| DepthCompactRecorderConfig {
                root: PathBuf::from(&config.microstructure_samples.depth_compact_archive_root),
                symbol: config.futures_pair.clone(),
                retention_days: config.microstructure_samples.depth_compact_retention_days,
            }),
    }
}
