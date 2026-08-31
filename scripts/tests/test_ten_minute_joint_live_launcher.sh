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

printf 'ten-minute joint live launcher isolation: PASS\n'
