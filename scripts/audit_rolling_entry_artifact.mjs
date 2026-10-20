import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";

const root = process.argv[2];
if (!root) throw new Error("usage: audit_rolling_entry_artifact.mjs OUTPUT_DIR");

const load = async (name) => JSON.parse(await readFile(resolve(root, name), "utf8"));
const verification = await load("verification.json");
const protocol = await load("protocol.json");
const report = await load("report.json");

if (
  verification.schema_version !== "rolling_entry_backtest_artifact.v1" ||
  verification.future_oos !== false ||
  verification.actionable !== false ||
  protocol.target !== "entry_event_time+600000ms" ||
  protocol.feature_cutoff !== "window_start+181000ms" ||
  protocol.embargo_ms !== 600000 ||
  report.future_oos !== false ||
  report.actionable !== false
) {
  throw new Error("rolling artifact protocol boundary mismatch");
}

for (const [name, expected] of Object.entries(verification.files_sha256)) {
  const bytes = await readFile(resolve(root, name));
  const actual = createHash("sha256").update(bytes).digest("hex");
  if (actual !== expected) throw new Error(`hash mismatch: ${name}`);
}

if (!(report.paired_test_samples > 0) || report.release_ready !== false) {
  throw new Error("rolling artifact report is not a non-release historical result");
}

console.log(
  `[审计通过] 配对测试 ${report.paired_test_samples}｜多尺度 LogLoss ${report.multiscale.log_loss.toFixed(4)}｜AUC ${report.multiscale.auc?.toFixed(4) ?? "--"}｜RESEARCH ONLY`,
);
