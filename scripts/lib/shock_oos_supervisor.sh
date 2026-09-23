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

shock_oos_gate_line() {
  python3 -c '
import json,sys,time
s=json.load(sys.stdin); now=int(time.time()*1000); retry=s.get("retry_at_ms")
remaining="--" if retry is None else f"{max(0,retry-now)/1000:.0f}s"
blockers=",".join(s.get("blockers") or []) or "等待完整五流质量"
phase=s.get("phase","--")
print(f"门禁 {phase:<24} | 恢复 {remaining:>4} | Raw Tape 持续 | {blockers}")
'
}
