#!/usr/bin/env bash

shock_oos_read_state() {
  python3 -c '
import json,sys
path,session=sys.argv[1:]
try:
    with open(path, encoding="utf-8") as handle: state=json.load(handle)
    if state.get("session_id") != session: raise SystemExit(1)
    print(json.dumps(state, separators=(",",":")))
except (OSError,ValueError):
    raise SystemExit(1)
' "$SHOCK_OOS_SUPERVISOR_STATUS" "$TRADING_SESSION_ID"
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
