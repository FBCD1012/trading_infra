mod classification;
mod contracts;
mod input;
mod lifecycle;
mod persistence;
mod report;
mod runtime;

pub use classification::{
    PathGeometryV1, PricingDirectionV1, PricingRelationV1, StrikeSurvivalV1,
    classify_path_geometry, classify_pricing_relation, classify_strike_survival,
    m2_signed_distance_bps, m3_signed_distance_bps, pricing_direction,
};
pub use contracts::{
    JOINT_SHADOW_SCHEMA, JointShadowPolicyV1, JointWindowInputV1, PathPhaseInputV1,
    PricingPhaseInputV1,
};
pub use input::{
    InputReasonV1, InputStatusV1, JointEvaluationV1, JointInterpretationV1, join_upstream_states,
};
pub use lifecycle::{
    JOINT_SHADOW_STATE_SCHEMA, JointSettlementV1, JointShadowEventV1, JointShadowIdentityV1,
    JointShadowStateV1, attach_joint_settlement, initialize_joint_shadow_state,
    upsert_joint_evaluation, validate_joint_shadow_state,
};
pub use persistence::{
    JOINT_SHADOW_EVENTS_FILE, JOINT_SHADOW_IDENTITY_FILE, JOINT_SHADOW_OPERATIONS_FILE,
    JOINT_SHADOW_REPORT_FILE, JOINT_SHADOW_STATE_FILE, load_joint_shadow_state,
    persist_joint_shadow_artifacts, persist_joint_shadow_state,
};
pub use report::{
    JointPathCoverageMetricV1, JointShadowAuditSummaryV1, JointShadowReportV1,
    build_joint_shadow_audit_summary, build_joint_shadow_report,
};
pub use runtime::{
    JOINT_SHADOW_LOCK_FILE, JOINT_SHADOW_RUNTIME_LOCK_FILE, JointShadowProgressV1,
    JointShadowUpdateV1, render_joint_event_lines, render_joint_progress_line,
    render_joint_snapshot, update_joint_shadow_from_dirs, update_joint_shadow_from_states,
};
