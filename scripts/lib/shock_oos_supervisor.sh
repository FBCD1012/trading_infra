#!/usr/bin/env bash

shock_oos_probe() {
  "$SHOCK_OOS_SUPERVISOR_BINARY" \
    --session-id "$TRADING_SESSION_ID" \
    --liquidity-health-url "$SHOCK_OOS_LIQUIDITY_HEALTH_URL" \
    --wall-health-url "$SHOCK_OOS_WALL_HEALTH_URL" \
    --gateway-status-url "$SHOCK_OOS_GATEWAY_STATUS_URL" \
    --state-path "$SHOCK_OOS_SUPERVISOR_STATE" \
    --output-path "$SHOCK_OOS_SUPERVISOR_STATUS" \
    --degraded-grace-ms "$SHOCK_OOS_DEGRADED_GRACE_MS" \
    --recovery-stable-ms "$SHOCK_OOS_RECOVERY_STABLE_MS"
}

shock_oos_state_field() {
  local field="$1"
  python3 -c 'import json,sys; print(json.load(sys.stdin).get(sys.argv[1], ""))' "$field"
}

shock_oos_state_bool() {
  local field="$1"
  python3 -c 'import json,sys; print("1" if json.load(sys.stdin).get(sys.argv[1]) is True else "0")' "$field"
}

shock_oos_state_blockers() {
  python3 -c 'import json,sys; print(",".join(json.load(sys.stdin).get("blockers") or []))'
}
