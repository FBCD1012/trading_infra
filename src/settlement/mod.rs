mod adapter;
mod dispatcher;
mod engine;
mod health;
mod model;
mod schema;
mod store;
mod trace;

pub use adapter::{AdapterRegistry, DeliveryReceipt, SettlementAdapter};
pub use dispatcher::SettlementDispatcher;
pub use engine::SettlementKernel;
pub use health::{SettlementHealth, load_health};
pub use model::{
    SettlementEvidence, SettlementId, SettlementState, SettlementTaskDraft, SettlementTrade,
};
pub use store::{
    Registration, SettlementStoreDiagnostics, SettlementTraceEvent, SqliteSettlementStore,
    StoredSettlementResult, StoredSettlementTask,
};
pub use trace::{SettlementTraceReport, format_trace, load_trace};
