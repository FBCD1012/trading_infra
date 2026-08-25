use anyhow::Context;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command as ProcessCommand,
};
use trading_infra::path_identity::paths_refer_same_location as research_paths_refer_same_location;

use trading_core::{
    crowd_entry_joint_path_model::{CrowdEntryJointPathArtifactV1, JointPathCalibrationStateV1},
    crowd_entry_joint_path_monte_carlo::JointPathSimulationConfig,
};

use crate::{
    command_cli::{
        TenMinuteM2Command, TenMinuteM2OosCommand, TenMinuteM2ShadowCommand, TenMinuteM3V3Command,
        TenMinuteM4Command, TenMinuteM4OosCommand, TenMinutePathRiskCommand,
        TenMinutePathRiskOosCommand, TenMinutePathRiskV2OosCommand,
    },
    crowd_entry_joint_path::{
        dataset::build_joint_frame_dataset,
        report::{
            ArtifactAcceptanceConfigV1, JointPathReportProvenanceV1, JointPathTrainingReportV1,
        },
        training::{
            JOINT_PATH_TRAINING_FEATURE_NAMES_V2, JointPathTrainingConfigV1, V5ComparisonSampleV1,
            train_joint_path_candidate,
        },
        walk_forward::PurgedWalkForwardConfigV1,
    },
    ten_minute_m2, ten_minute_m4, ten_minute_path_risk, ten_minute_path_risk_v2,
};

mod crowd_entry_joint_path;
pub mod fusion_update;
pub mod m0_dataset;
pub mod m0_lead5m;
pub mod m0_train;
pub mod microstructure_reports;
pub mod reports;
mod ten_minute;

pub use crowd_entry_joint_path::{
    build as build_joint_path, load_v5_comparison_samples, validate as validate_joint_path,
};
pub use ten_minute::{dispatch_m2, dispatch_m4, dispatch_path_risk};
