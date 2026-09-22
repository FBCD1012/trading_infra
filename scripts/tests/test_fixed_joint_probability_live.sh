#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
launcher="$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh"
bash "$launcher" --help | rg -q -- '--artifact'
set +e
output="$(bash "$launcher" --collector-binary /private/tmp/no-such-fixed-joint-oos-binary --artifact /private/tmp/no-such-fixed-joint-artifact 2>&1)"
status=$?
set -e
[[ "$status" == 78 ]]
[[ "$output" == *missing* ]]
printf '%s\n' 'fixed joint launcher configuration tests passed'
