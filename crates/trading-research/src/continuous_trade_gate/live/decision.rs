//! Operator-selected opportunity rule, not a fitted model or trading authorization.
use anyhow::{ensure, Result};
use serde_json::{json, Value};

pub(super) fn policy() -> Value {
    json!({"schema_version":"state_direction_filter.v1", "minimum_direction_probability":0.56,
        "up_minimum":0.56,"down_up_maximum":0.44,"inclusive":true,"actionable":false})
}

pub(super) fn opportunity(up: f64) -> Result<Value> {
    ensure!(
        up.is_finite() && (0.0..=1.0).contains(&up),
        "STATE_OPPORTUNITY_PROBABILITY"
    );
    // Compare raw UP probabilities, not displayed rounding or 1 - threshold;
    // the latter introduces an asymmetric one-ULP boundary at exactly 44% UP.
    let direction = if up >= 0.56 {
        Some("UP")
    } else if up <= 0.44 {
        Some("DOWN")
    } else {
        None
    };
    Ok(
        json!({"policy":policy(),"selected":direction.is_some(),"direction":direction,
        "direction_probability":up.max(1.0-up),"actionable":false,
        "reason":if direction.is_some(){"DIRECTION_THRESHOLD_PASSED"}else{"BELOW_DIRECTION_THRESHOLD"}}),
    )
}
