#!/usr/bin/env bash
set -euo pipefail

ROOT=""
OUTPUT=""
MIN_BYTES="52428800"
INCLUDE_ACTIVE="0"

usage() {
  printf '%s\n' \
    "Usage: scripts/audit_artifact_duplicates.sh --root PATH --output PATH [options]" \
    "" \
    "  --min-bytes N       Ignore files smaller than N bytes (default: 52428800)" \
    "  --include-active    Include active/recovery artifact roots" \
    "  -h, --help          Show this help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --root) ROOT="${2:?missing value}"; shift 2 ;;
    --output) OUTPUT="${2:?missing value}"; shift 2 ;;
    --min-bytes) MIN_BYTES="${2:?missing value}"; shift 2 ;;
    --include-active) INCLUDE_ACTIVE="1"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ -n "$ROOT" && -n "$OUTPUT" ]] || { usage >&2; exit 2; }
[[ "$MIN_BYTES" =~ ^[0-9]+$ ]] || { printf 'min-bytes must be a non-negative integer\n' >&2; exit 2; }
[[ -d "$ROOT" && ! -L "$ROOT" ]] || { printf 'audit root must be a real directory: %s\n' "$ROOT" >&2; exit 66; }

ROOT="$(cd "$ROOT" && pwd -P)"
OUTPUT_PARENT="$(dirname "$OUTPUT")"
mkdir -p "$OUTPUT_PARENT"
OUTPUT_PARENT="$(cd "$OUTPUT_PARENT" && pwd -P)"
OUTPUT="$OUTPUT_PARENT/$(basename "$OUTPUT")"
[[ "$OUTPUT" != "$ROOT" ]] || { printf 'output cannot replace the audit root\n' >&2; exit 64; }

CANDIDATES="$OUTPUT_PARENT/.duplicate-candidates.$$.tsv"
SORTED="$OUTPUT_PARENT/.duplicate-candidates.$$.sorted.tsv"
REPORT="$OUTPUT_PARENT/.duplicate-report.$$.tsv"
cleanup() {
  rm -f "$CANDIDATES" "$SORTED" "$REPORT"
}
trap cleanup EXIT HUP INT TERM
: >"$CANDIDATES"

file_size() {
  if stat -f '%z' "$1" >/dev/null 2>&1; then
    stat -f '%z' "$1"
  else
    stat -c '%s' "$1"
  fi
}

file_sha256() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    printf 'no SHA-256 command is available\n' >&2
    return 69
  fi
}

while IFS= read -r -d '' path; do
  [[ "$path" != "$OUTPUT" ]] || continue
  relative="${path#"$ROOT"/}"
  if [[ "$INCLUDE_ACTIVE" != "1" ]]; then
    case "$relative" in
      market_tape_v1/*|runtime_resets/*|archived_worktrees/*|data_quality/*) continue ;;
    esac
  fi
  case "$path" in
    *$'\t'*|*$'\n'*)
      printf 'audit refuses paths containing tabs or newlines: %s\n' "$path" >&2
      exit 65
      ;;
  esac
  size="$(file_size "$path")"
  [[ "$size" =~ ^[0-9]+$ ]] || { printf 'invalid file size: %s\n' "$path" >&2; exit 74; }
  ((size >= MIN_BYTES)) || continue
  sha256="$(file_sha256 "$path")"
  printf '%s\t%s\t%s\n' "$size" "$sha256" "$path" >>"$CANDIDATES"
done < <(find "$ROOT" -type f -print0)

LC_ALL=C sort -t $'\t' -k1,1n -k2,2 -k3,3 "$CANDIDATES" >"$SORTED"
awk -F '\t' '
  BEGIN {
    OFS = "\t"
    print "sha256", "size_bytes", "canonical_path", "duplicate_path", "reclaimable_bytes"
  }
  function flush_group(    i) {
    if (count > 1) {
      for (i = 2; i <= count; i++) {
        print group_hash, group_size, paths[1], paths[i], group_size
      }
    }
    delete paths
    count = 0
  }
  {
    key = $1 SUBSEP $2
    if (count > 0 && key != group_key) {
      flush_group()
    }
    if (count == 0) {
      group_key = key
      group_size = $1
      group_hash = $2
    }
    count++
    paths[count] = $3
  }
  END { flush_group() }
' "$SORTED" >"$REPORT"

mv "$REPORT" "$OUTPUT"
rows="$(awk 'END { count = NR - 1; if (count < 0) count = 0; print count }' "$OUTPUT")"
bytes="$(awk -F '\t' 'NR > 1 { total += $5 } END { printf "%.0f", total + 0 }' "$OUTPUT")"
printf '[审计] 精确重复=%s · 可回收字节=%s · 清单=%s\n' "$rows" "$bytes" "$OUTPUT"
