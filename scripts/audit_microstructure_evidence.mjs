#!/usr/bin/env node

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const EXPECTED_FILES = [
  "evidence.jsonl",
  "manifest.json",
  "rejections.jsonl",
  "report.json",
  "states.jsonl",
];
const COMPONENTS = ["trade", "response", "depth", "wall", "regime"];

function check(condition, code) {
  if (!condition) throw new Error(code);
}

function sha256(bytes) {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}

function u64le(value) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64LE(BigInt(value));
  return bytes;
}

function treeFiles(root, current = root, output = []) {
  const entries = fs.readdirSync(current, { withFileTypes: true });
  entries.sort((left, right) => Buffer.from(left.name).compare(Buffer.from(right.name)));
  for (const entry of entries) {
    const absolute = path.join(current, entry.name);
    if (entry.isDirectory()) treeFiles(root, absolute, output);
    else if (entry.isFile()) output.push(path.relative(root, absolute));
    else throw new Error(`SOURCE_UNSUPPORTED_ENTRY:${absolute}`);
  }
  return output;
}

function hashTree(root) {
  const hash = crypto.createHash("sha256");
  for (const relative of treeFiles(root).sort()) {
    const name = Buffer.from(relative);
    const bytes = fs.readFileSync(path.join(root, relative));
    hash.update(u64le(name.length));
    hash.update(name);
    hash.update(u64le(bytes.length));
    hash.update(bytes);
  }
  return hash.digest("hex");
}

function sourceHash(source) {
  const stat = fs.statSync(source);
  return stat.isDirectory() ? hashTree(source) : sha256(fs.readFileSync(source));
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, "utf8"));
}

function readJsonLines(file) {
  const text = fs.readFileSync(file, "utf8");
  if (text.length === 0) return { rows: [], lines: [] };
  check(text.endsWith("\n"), `JSONL_FINAL_NEWLINE:${path.basename(file)}`);
  const lines = text.slice(0, -1).split("\n");
  check(lines.every((line) => line.length > 0), `JSONL_EMPTY_LINE:${path.basename(file)}`);
  return { rows: lines.map((line) => JSON.parse(line)), lines };
}

function countBy(rows, key) {
  const counts = new Map();
  for (const row of rows) counts.set(row[key], (counts.get(row[key]) ?? 0) + 1);
  return Object.fromEntries([...counts.entries()].sort(([left], [right]) => left.localeCompare(right)));
}

function audit(root) {
  check(root, "USAGE:audit_microstructure_evidence.mjs <output-dir>");
  const actualFiles = fs.readdirSync(root).sort();
  check(JSON.stringify(actualFiles) === JSON.stringify(EXPECTED_FILES), "OUTPUT_FILE_SET");

  const manifest = readJson(path.join(root, "manifest.json"));
  const report = readJson(path.join(root, "report.json"));
  check(manifest.schema_version === "microstructure_evidence_replay_manifest.v1", "MANIFEST_PROTOCOL");
  check(report.schema_version === "microstructure_evidence_replay_report.v1", "REPORT_PROTOCOL");
  for (const record of [manifest, report]) {
    check(record.future_oos === false, "FUTURE_OOS_DECLARATION");
    check(record.actionable === false, "ACTIONABLE_DECLARATION");
    check(record.probability_changed === false, "PROBABILITY_CHANGE_DECLARATION");
  }

  for (const [name, expected] of Object.entries(manifest.files_sha256)) {
    const file = path.join(root, name);
    check(fs.existsSync(file), `MISSING_PAYLOAD:${name}`);
    check(sha256(fs.readFileSync(file)) === expected, `HASH_MISMATCH:${name}`);
  }
  check(
    JSON.stringify(manifest.source_hashes) === JSON.stringify(report.source_hashes),
    "SOURCE_HASH_DECLARATION_MISMATCH",
  );
  for (const [source, expected] of Object.entries(manifest.source_hashes)) {
    check(fs.existsSync(source), `SOURCE_MISSING:${source}`);
    check(sourceHash(source) === expected, `SOURCE_HASH_MISMATCH:${source}`);
  }

  const evidenceFile = readJsonLines(path.join(root, "evidence.jsonl"));
  const stateFile = readJsonLines(path.join(root, "states.jsonl"));
  const rejectionFile = readJsonLines(path.join(root, "rejections.jsonl"));
  const evidence = evidenceFile.rows;
  const states = stateFile.rows;
  const rejections = rejectionFile.rows;
  check(evidence.length === states.length, "EVIDENCE_STATE_COUNT");
  check(report.cohort.accepted === evidence.length, "ACCEPTED_COUNT");
  check(report.cohort.rejected === rejections.length, "REJECTED_COUNT");
  check(report.cohort.total === evidence.length + rejections.length, "COHORT_CONSERVATION");

  let previousAsOf = -1;
  const identities = new Set();
  const availability = Object.fromEntries(
    COMPONENTS.map((component) => [component, { available: 0, unavailable: 0 }]),
  );
  for (let index = 0; index < evidence.length; index += 1) {
    const row = evidence[index];
    const raw = evidenceFile.lines[index];
    check(row.protocol === "microstructure_evidence.v1", "EVIDENCE_PROTOCOL");
    check(Number.isSafeInteger(row.as_of_ms) && row.as_of_ms > previousAsOf, "AS_OF_ORDER");
    previousAsOf = row.as_of_ms;
    check(!identities.has(row.identity_sha256), "EVIDENCE_IDENTITY_DUPLICATE");
    identities.add(row.identity_sha256);
    check(/^sha256:[0-9a-f]{64}$/.test(row.identity_sha256), "EVIDENCE_IDENTITY_FORMAT");
    const canonical = raw.replace(
      /"identity_sha256":"sha256:[0-9a-f]{64}"/,
      '"identity_sha256":""',
    );
    check(`sha256:${sha256(Buffer.from(canonical))}` === row.identity_sha256, "EVIDENCE_IDENTITY_HASH");
    check(states[index].evidence_identity_sha256 === row.identity_sha256, "STATE_EVIDENCE_IDENTITY");
    for (const component of COMPONENTS) {
      const envelope = row[component];
      check(envelope.clock.available_at_ms <= row.as_of_ms, `FUTURE_AVAILABILITY:${component}`);
      if (envelope.availability === "AVAILABLE") {
        availability[component].available += 1;
        check(envelope.facts !== null, `AVAILABLE_WITHOUT_FACTS:${component}`);
      } else {
        availability[component].unavailable += 1;
        check(
          typeof envelope.availability?.UNAVAILABLE?.reason === "string" &&
            envelope.availability.UNAVAILABLE.reason.length > 0,
          `UNAVAILABLE_WITHOUT_REASON:${component}`,
        );
        check(envelope.facts === null, `UNAVAILABLE_WITH_FACTS:${component}`);
      }
    }
    if (row.wall.facts !== null) {
      check(row.wall.facts.completeness === "SAMPLED_PROJECTION", "WALL_COMPLETENESS");
      check(row.wall.facts.event_history_complete === false, "WALL_EVENT_HISTORY_CLAIM");
    }
  }
  for (const component of COMPONENTS) {
    check(
      availability[component].available ===
          report.component_availability?.[component]?.available &&
        availability[component].unavailable ===
          report.component_availability?.[component]?.unavailable,
      `AVAILABILITY_COUNT_MISMATCH:${component}`,
    );
  }

  const prevalence = countBy(states, "label");
  check(JSON.stringify(prevalence) === JSON.stringify(report.state_prevalence), "STATE_PREVALENCE");
  const withContradictions = states.filter(
    (state) => Array.isArray(state.contradicting_fact_ids) && state.contradicting_fact_ids.length > 0,
  ).length;
  check(
    report.contradiction_prevalence.with_contradictions === withContradictions &&
      report.contradiction_prevalence.without_contradictions === states.length - withContradictions,
    "CONTRADICTION_PREVALENCE",
  );
  check(!fs.existsSync(path.join(root, "probability.json")), "PROBABILITY_OUTPUT_PRESENT");
  check(!fs.existsSync(path.join(root, "predictions.json")), "PREDICTION_OUTPUT_PRESENT");

  process.stdout.write(
    `PASS accepted=${evidence.length} rejected=${rejections.length} identities=${identities.size} probability_changed=false\n`,
  );
}

try {
  audit(process.argv[2]);
} catch (error) {
  process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
  process.exitCode = 1;
}
