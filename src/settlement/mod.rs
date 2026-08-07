mod adapter;
mod archive;
mod dispatcher;
mod engine;
mod health;
mod maintenance;
mod model;
mod schema;
mod shadow;
mod store;
mod trace;

pub use adapter::{AdapterRegistry, DeliveryReceipt, SettlementAdapter};
pub use archive::{
    ArchivedLegacyPendingFile, LegacyPendingArchive, LegacyPendingFile,
    archive_kernel_legacy_pending_files, known_legacy_pending_files,
};
pub use dispatcher::{SettlementDispatchReport, SettlementDispatcher};
pub use engine::SettlementKernel;
pub use health::{SettlementHealth, load_health};
pub use maintenance::{SettlementCheckpoint, SettlementIndexPreparation, SettlementMaintenance};
pub use model::{
    SettlementEvidence, SettlementId, SettlementState, SettlementTaskDraft, SettlementTrade,
};
pub use shadow::{SettlementCompatibilityContract, SettlementShadowComparison, reconcile_shadow};
pub use store::{
    Registration, SettlementCleanupStats, SettlementStoreDiagnostics, SettlementTraceEvent,
    SqliteSettlementStore, StoredSettlementResult, StoredSettlementTask,
};
pub use trace::{SettlementTraceReport, format_trace, load_trace};
