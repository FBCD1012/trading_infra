mod adapter;
mod dispatcher;
mod engine;
mod health;
mod maintenance;
mod schema;
mod shadow;
mod store;
mod trace;

pub use adapter::{
    AdapterRegistry, DeliveryReceipt, SettlementAdapter, SettlementAdapterContract,
    resolve_typed_payload,
};
pub use dispatcher::{SettlementDispatchReport, SettlementDispatcher};
pub use engine::SettlementKernel;
pub use health::{SettlementHealth, load_health};
pub use maintenance::{SettlementCheckpoint, SettlementIndexPreparation, SettlementMaintenance};
pub use shadow::{SettlementCompatibilityContract, SettlementShadowComparison, reconcile_shadow};
pub use store::{
    Registration, SettlementCleanupStats, SettlementStoreDiagnostics, SettlementTraceEvent,
    SqliteSettlementStore, StoredSettlementResult, StoredSettlementTask,
};
pub use trace::{SettlementTraceReport, format_trace, load_trace};
pub use trading_core::settlement::{
    SettlementEvidence, SettlementId, SettlementState, SettlementTaskDraft, SettlementTrade,
};
