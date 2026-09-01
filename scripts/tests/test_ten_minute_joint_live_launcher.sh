#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_joint_live.sh"

bash -n "$SCRIPT"
help="$(bash "$SCRIPT" --help)"
grep -q -- '--pricing-database' <<<"$help"
grep -q -- '--m2-dir' <<<"$help"
grep -q -- '--path-risk-dir' <<<"$help"
grep -q -- '--joint-dir' <<<"$help"
grep -q 'start_ten_minute_pricing_source.sh' "$SCRIPT"
grep -q 'start_ten_minute_m2_shadow.sh' "$SCRIPT"
grep -q 'start_ten_minute_path_risk_v2_future_oos.sh' "$SCRIPT"
grep -q 'start_ten_minute_joint_shadow.sh' "$SCRIPT"
grep -q 'file_is_fresh "$SAMPLES"' "$SCRIPT"
grep -q -- '--takeover-stale' "$SCRIPT"
grep -q '定价样本预热' "$SCRIPT"
if grep -q 'wait_for_fresh_file.*"$SAMPLES"' "$SCRIPT"; then
  printf 'joint live launcher must not block all downstream models on pricing freshness\n' >&2
  exit 1
fi
python3 - "$SCRIPT" <<'PY'
import pathlib, sys
text = pathlib.Path(sys.argv[1]).read_text()
assert 'wait_for_fresh_file \\\n  "$SAMPLES"' not in text
pricing = text.index('start_pricing\n')
m2 = text.index('start_m2\n', pricing)
path = text.index('start_path\n', m2)
joint = text.index('start_joint\n', path)
assert pricing < m2 < path < joint
PY
if grep -Fq '"${takeover_args[@]}"' "$SCRIPT"; then
  printf 'joint live launcher must not expand an empty array under macOS Bash 3.2 set -u\n' >&2
  exit 1
fi

if grep -Eq 'polymarket|crowd.entry|start_clean_research|start_research_supervised|trading_system run' "$SCRIPT"; then
  printf 'joint live launcher must not start strategy or unrelated research modules\n' >&2
  exit 1
fi

fixture="$(mktemp -d "${TMPDIR:-/tmp}/joint-live-launcher.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
mkdir -p "$fixture/m2/models" "$fixture/path-candidate"
printf '#!/usr/bin/env bash\nexit 0\n' >"$fixture/runtime"
cp "$fixture/runtime" "$fixture/research"
cp "$fixture/runtime" "$fixture/joint"
chmod +x "$fixture/runtime" "$fixture/research" "$fixture/joint"
printf 'dry_run: true\n' >"$fixture/config.yaml"
printf '{}\n' >"$fixture/m2/m2_future_oos_state_v2.json"
printf '{}\n' >"$fixture/m2/models/m2_z_only.v2.json"
printf '{}\n' >"$fixture/m2/models/m3_distance_shadow.v2.json"

cat >"$fixture/old-research" <<'EOF'
#!/usr/bin/env bash
if [[ "$*" == "ten-minute-path-risk oos-raw-v2 --help" ]]; then
  printf '%s\n' 'unrecognized subcommand oos-raw-v2' >&2
  exit 64
fi
exit 0
EOF
chmod +x "$fixture/old-research"

cat >"$fixture/old-runtime" <<'EOF'
#!/usr/bin/env bash
if [[ "$*" == "ten-minute-pricing-source --help" ]]; then
  printf '%s\n' "error: unrecognized subcommand 'ten-minute-pricing-source'" >&2
  exit 2
fi
exit 0
EOF
chmod +x "$fixture/old-runtime"

validated="$(bash "$SCRIPT" \
  --config "$fixture/config.yaml" \
  --runtime-binary "$fixture/runtime" \
  --research-binary "$fixture/research" \
  --joint-binary "$fixture/joint" \
  --m2-dir "$fixture/m2" \
  --path-candidate-dir "$fixture/path-candidate" \
  --validate-only)"
grep -q 'RESEARCH ONLY · NO TRADE' <<<"$validated"

set +e
unsupported_output="$(bash "$SCRIPT" \
  --config "$fixture/config.yaml" \
  --runtime-binary "$fixture/runtime" \
  --research-binary "$fixture/old-research" \
  --joint-binary "$fixture/joint" \
  --m2-dir "$fixture/m2" \
  --path-candidate-dir "$fixture/path-candidate" \
  --validate-only 2>&1)"
unsupported_status=$?
set -e
if [[ "$unsupported_status" == "0" ]]; then
  printf 'joint live launcher accepted a research binary without RAW Path Risk support\n' >&2
  exit 1
fi
grep -q 'research binary does not support Path Risk RAW OOS' <<<"$unsupported_output"

set +e
unsupported_runtime_output="$(bash "$SCRIPT" \
  --config "$fixture/config.yaml" \
  --runtime-binary "$fixture/old-runtime" \
  --research-binary "$fixture/research" \
  --joint-binary "$fixture/joint" \
  --m2-dir "$fixture/m2" \
  --path-candidate-dir "$fixture/path-candidate" \
  --validate-only 2>&1)"
unsupported_runtime_status=$?
set -e
if [[ "$unsupported_runtime_status" == "0" ]]; then
  printf 'joint live launcher accepted a runtime binary without pricing-source support\n' >&2
  exit 1
fi
grep -q 'runtime binary does not support ten-minute pricing source' <<<"$unsupported_runtime_output"

printf 'ten-minute joint live launcher isolation: PASS\n'
