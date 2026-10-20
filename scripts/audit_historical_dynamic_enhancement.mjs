// Independent, read-only arithmetic and cohort audit of the Rust experiment.
import fs from 'node:fs';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';

const [output, history] = process.argv.slice(2);
assert(output && history, 'usage: node audit_historical_dynamic_enhancement.mjs OUTPUT HISTORY');
const read = path => JSON.parse(fs.readFileSync(path, 'utf8'));
const hash = path => crypto.createHash('sha256').update(fs.readFileSync(path)).digest('hex');
const rows = read(`${output}/predictions.json`);
const report = read(`${output}/report.json`);
const prior = fs.readFileSync(`${history}/test_predictions.jsonl`, 'utf8').trim().split('\n').map(JSON.parse);
const priorById = new Map(prior.map(r => [r.evidence.event_id, r]));
const close = (actual, expected, label) => assert(Math.abs(actual - expected) < 1e-10, `${label}: ${actual} != ${expected}`);
assert.equal(rows.length, report.test_events);
assert.equal(rows.length, prior.length);
assert.equal(new Set(rows.map(r => r.event_id)).size, rows.length);
assert.equal(priorById.size, prior.length);
assert.equal(new Set(rows.map(r => new Date(r.window_start_ms).toISOString().slice(0, 10))).size, report.test_utc_days);
const families = ['trade', 'range_depth', 'trade_range_depth'];
const getters = {base: r => r.base};
for (const f of families) for (const v of ['expert', 'fixed50', 'dynamic', 'calibrated']) getters[`${f}.${v}`] = r => r.variants[f][v];
let missingFallbacks = 0;
for (const r of rows) {
  const p = priorById.get(r.event_id);
  assert(p, r.event_id);
  assert.equal(r.base, p.joint_probability);
  assert.equal(r.actual_up, p.evidence.actual_up);
  assert.equal(r.window_start_ms, p.evidence.window_start_ms);
  assert.equal(r.target_ms, r.window_start_ms + 600000);
  assert.equal(r.fold, p.fold);
  for (const get of Object.values(getters)) assert(Number.isFinite(get(r)) && get(r) >= 0 && get(r) <= 1);
  for (const f of families) {
    const v = r.variants[f];
    assert(Number.isFinite(v.weight) && v.weight >= 0 && v.weight <= 1);
    close(v.dynamic, r.base + v.weight * (v.expert - r.base), `${r.event_id}:${f}:blend`);
    if (!v.eligible) {
      missingFallbacks++;
      assert(v.rejection);
      assert.equal(v.weight, 0);
      for (const key of ['expert', 'fixed50', 'dynamic', 'calibrated']) assert.equal(v[key], r.base);
    } else {
      close(v.fixed50, (r.base + v.expert) / 2, `${r.event_id}:${f}:fixed50`);
    }
  }
  if (r.depth) r.depth.observed_at_ms.forEach((t, i) => {
    const cutoff = r.window_start_ms + [0, 120000, 180000][i];
    assert(t <= cutoff && cutoff - t <= 60000);
  });
}

function metrics(group, get) {
  let loss = 0, brier = 0, correct = 0, corrections = 0, harms = 0;
  const bins = Array.from({length: 10}, () => [0, 0, 0]);
  const ordered = group.map(r => [get(r), Number(r.actual_up)]).sort((a, b) => a[0] - b[0]);
  let positiveRank = 0, positives = 0;
  for (let i = 0; i < ordered.length;) {
    let end = i + 1;
    while (end < ordered.length && ordered[end][0] === ordered[i][0]) end++;
    const rank = (i + 1 + end) / 2;
    for (let j = i; j < end; j++) if (ordered[j][1]) { positiveRank += rank; positives++; }
    i = end;
  }
  for (const r of group) {
    const p = get(r), y = Number(r.actual_up), c = Math.max(1e-9, Math.min(1 - 1e-9, p));
    loss -= y * Math.log(c) + (1 - y) * Math.log(1 - c);
    brier += (p - y) ** 2;
    const hit = (p >= 0.5) === r.actual_up, baseHit = (r.base >= 0.5) === r.actual_up;
    correct += Number(hit); corrections += Number(hit && !baseHit); harms += Number(!hit && baseHit);
    const bin = bins[Math.min(9, Math.floor(10 * p))]; bin[0]++; bin[1] += p; bin[2] += y;
  }
  const n = group.length, negatives = n - positives;
  return {log_loss: loss / n, brier: brier / n, auc: positives && negatives ? (positiveRank - positives * (positives + 1) / 2) / (positives * negatives) : null,
    ece: bins.reduce((s, b) => s + Math.abs(b[1] - b[2]), 0) / n, accuracy: correct / n, corrections, harms};
}
const results = [];
for (const [name, get] of Object.entries(getters)) {
  const m = metrics(rows, get), expected = report.aggregate[name];
  for (const [key, value] of Object.entries(m)) value === null ? assert.equal(expected[key], null) : close(value, expected[key], `${name}:${key}`);
  results.push({model: name, ...m});
}
for (const f of report.folds) {
  const cohort = rows.filter(r => r.fold === f.fold);
  assert.equal(cohort.length, f.test_events);
  for (const [name, get] of Object.entries(getters)) for (const [key, value] of Object.entries(metrics(cohort, get))) {
    value === null ? assert.equal(f.metrics[name][key], null) : close(value, f.metrics[name][key], `${f.fold}:${name}:${key}`);
  }
  const prepared = read(`${output}/fold_${String(f.fold).padStart(2, '0')}/prepared.json`);
  for (const r of prepared) {
    const e = r.evidence, block = f.blocks.find(b => b[0] === e.partition);
    assert(block && e.window_start_ms >= block[1] && e.target_settlement_ms < block[2]);
    assert(e.base_selected_through_ms < e.window_start_ms && e.joint_selected_through_ms < e.window_start_ms);
  }
}
const depth = read(`${output}/depth_audit.json`);
for (const d of depth.filter(d => d.status === 'VERIFIED')) assert.equal(hash(d.path), d.sha256);
console.log(JSON.stringify({audit: 'PASS',test_events: rows.length,utc_days: report.test_utc_days,folds: report.folds.length,
  exact_base_identity_matches: rows.length,unavailable_family_fallbacks: missingFallbacks,depth_archives_verified: depth.filter(d => d.status === 'VERIFIED').length,
  predictions_sha256: hash(`${output}/predictions.json`),report_sha256: hash(`${output}/report.json`),results}, null, 2));
