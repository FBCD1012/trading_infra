// Independent read-only replay of a frozen Rust experiment. No fitting writes,
// collection calls, or live model changes. Optional audit output is create-only.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
const root = process.argv[2];
assert(root, 'usage: node scripts/audit_continuous_trade_gate.mjs RESULT_DIRECTORY [AUDIT_JSON]');
const read = n => JSON.parse(fs.readFileSync(path.join(root, `${n}.json`), 'utf8'));
const sha = b => crypto.createHash('sha256').update(b).digest('hex');
const protocol = read('protocol'), report = read('report'), rows = read('dataset');
const saved = read('predictions'), state = read('model'), context = read('context_gate_model');
const priorBytes = fs.readFileSync(path.join(root, 'prior_model.json'));
const prior = JSON.parse(priorBytes), expert = prior.trade.expert;
const close = (a, b, name) => assert(Math.abs(a - b) < 1e-12, `${name}: ${a} != ${b}`);
for (const [n, hash] of Object.entries(report.hashes)) {
  assert.equal(sha(fs.readFileSync(path.join(root, `${n}.json`))), hash, n);
}
assert.equal(sha(priorBytes), '10603317ffa17e7c8d284230644c05ee59e5c86b8cc3316639b4e34ce17978f5');
for (const m of [state, context]) {
  assert.equal(m.prior_json, priorBytes.toString());
  assert.equal(m.prior_sha256, sha(priorBytes));
  assert.equal(m.feature_protocol, 'joint_continuous_depth_features.v2');
  assert.equal(m.selected_through_ms, protocol.test_start_ms - 1);
  assert.equal(m.actionable, false);
}
for (const [f, hash] of Object.entries(read('evidence').sources)) {
  assert.equal(sha(fs.readFileSync(f)), hash, `source changed: ${f}`);
}
function tree(t, x) {
  if (t.Leaf !== undefined) return t.Leaf;
  const n = t.Split;
  return tree(x[n.feature] <= n.threshold ? n.left : n.right, x);
}
function simplex(v) {
  let sum = 0, theta = 0;
  [...v].sort((a, b) => b - a).forEach((x, i) => {
    sum += x; const t = (sum - 1) / (i + 1); if (x > t) theta = t;
  });
  const q = v.map(x => Math.max(0, x - theta)), total = q.reduce((a, b) => a + b, 0);
  return q.map(x => (1 - 3e-9) * x / total + 1e-9);
}
const indices = Array.from({ length: 18 }, (_, i) => i);
for (const phase of [18, 45, 72]) for (const h of [0, 9, 18]) for (let j = 0; j < 5; j++) indices.push(phase + h + j);
function expertP(c) {
  const x = indices.map(i => c[i]); assert.equal(x.length, expert.width);
  let p = [...expert.prior];
  for (const t of expert.trees) { const d = tree(t, x); p = simplex(p.map((v, k) => v + expert.learning_rate * d[k])); }
  return p[0] / (p[0] + p[1]);
}
const gateX = (r, e, depth) => [r.base, e - r.base, ...(depth ? [0, 13, 16, 17, 18].map(i => r.depth[i]) : [])];
const blend = (b, e, w) => w === 0 ? b : b + w * (e - b);
const train = rows.filter(r => r.depth && r.target_ms + protocol.purge_ms < protocol.test_start_ms);
const smooth = p => 1e-9 + (1 - 2e-9) * p;
// Refit each predeclared shallow gate independently; test rows never enter here.
function optimum(rs) {
  const derivative = w => rs.reduce((s, r) => {
    const p = smooth(blend(r.base, r.e, w));
    return s + (1 - 2e-9) * (r.e - r.base) * (p - r.y) / (p * (1 - p)) + 2 * protocol.lambda * w;
  }, 0);
  let w;
  if (derivative(0) >= 0) w = 0;
  else if (derivative(1) <= 0) w = 1;
  else { let a = 0, b = 1; for (let i = 0; i < 64; i++) { const m = (a + b) / 2; if (derivative(m) < 0) a = m; else b = m; } w = (a + b) / 2; }
  const cost = rs.reduce((s, r) => { const p = smooth(blend(r.base, r.e, w)); return s - (r.y ? Math.log(p) : Math.log1p(-p)) + protocol.lambda * w * w; }, 0);
  return { w, cost };
}
function refit(depth) {
  const rs = train.map(r => { const e = expertP(r.context); return { ...r, e, y: r.outcome === 0 ? 1 : 0, x: gateX(r, e, depth) }; });
  const parent = optimum(rs); let best, bestCost = parent.cost - 1e-6;
  for (let f = 0; f < rs[0].x.length; f++) {
    const sorted = [...rs].sort((a, b) => a.x[f] - b.x[f]);
    for (let i = protocol.minimum_leaf; i <= rs.length - protocol.minimum_leaf; i++) {
      if (sorted[i - 1].x[f] === sorted[i].x[f]) continue;
      const cost = optimum(sorted.slice(0, i)).cost + optimum(sorted.slice(i)).cost;
      if (cost < bestCost) { bestCost = cost; best = { feature: f, threshold: sorted[i - 1].x[f] }; }
    }
  }
  if (!best) return { Leaf: { weight: parent.w, samples: rs.length } };
  const left = rs.filter(r => r.x[best.feature] <= best.threshold), right = rs.filter(r => r.x[best.feature] > best.threshold);
  return { Split: { ...best, left: { Leaf: { weight: optimum(left).w, samples: left.length } }, right: { Leaf: { weight: optimum(right).w, samples: right.length } } } };
}
function compareTree(a, b) {
  if (a.Leaf) { assert(b.Leaf); close(a.Leaf.weight, b.Leaf.weight, 'learned weight'); assert.equal(a.Leaf.samples, b.Leaf.samples); }
  else { assert(b.Split); assert.equal(a.Split.feature, b.Split.feature); close(a.Split.threshold, b.Split.threshold, 'split'); compareTree(a.Split.left, b.Split.left); compareTree(a.Split.right, b.Split.right); }
}
compareTree(refit(true), state.gate.root); compareTree(refit(false), context.gate.root);
const test = rows.filter(r => r.window_start_ms >= protocol.test_start_ms);
assert.equal(saved.length, test.length);
const rebuilt = test.map((r, i) => {
  const s = saved[i], e = expertP(r.context);
  assert.equal(r.window_start_ms, s.window_start_ms); assert.equal(r.outcome === 0, s.actual_up);
  const oldX = [r.base, e - r.base, ...[22, 31, 40, 76].map(i => r.context[i])];
  const oldW = tree(prior.trade.gate.root, oldX).weight, oldP = blend(r.base, e, oldW);
  const weights = [state, context].map(m => r.depth ? tree(m.gate.root, gateX(r, e, m.use_depth)).weight : oldW);
  const ps = weights.map(w => blend(r.base, e, w));
  for (const [j, d] of [s.state, s.context_only].entries()) {
    close(e, d.expert, 'expert'); close(oldW, d.prior_weight, 'old weight'); close(oldP, d.prior, 'old probability');
    close(weights[j], d.weight, 'weight'); close(ps[j], d.probability, 'new probability');
    if (!r.depth) assert.equal(d.probability, d.prior);
  }
  return { y: r.outcome === 0, depth: !!r.depth, original_joint: r.base, frozen_prior: oldP, context_gate: ps[1], radius_gate: ps[0] };
});
function metrics(rs, key) {
  const n = rs.length, up = rs.filter(r => r.y), down = rs.filter(r => !r.y);
  let wins = 0; for (const a of up) for (const b of down) wins += a[key] > b[key] ? 1 : a[key] === b[key] ? .5 : 0;
  return { samples: n, log_loss: rs.reduce((s, r) => { const p = Math.max(1e-9, Math.min(1 - 1e-9, r[key])); return s - Math.log(r.y ? p : 1 - p); }, 0) / n,
    brier: rs.reduce((s, r) => s + (r[key] - Number(r.y)) ** 2, 0) / n,
    auc: up.length && down.length ? wins / (up.length * down.length) : null };
}
const score = {};
for (const [group, cohort] of [['all_trade', rebuilt], ['eligible_depth', rebuilt.filter(r => r.depth)]]) {
  score[group] = {};
  for (const key of ['original_joint', 'frozen_prior', 'context_gate', 'radius_gate']) {
    const m = metrics(cohort, key), expected = report[group][key].enhanced;
    close(m.log_loss, expected.log_loss, `${group}/${key}/LL`);
    close(m.brier, expected.brier, `${group}/${key}/Brier`);
    if (m.auc !== null) close(m.auc, expected.auc, `${group}/${key}/AUC`);
    score[group][key] = m;
  }
}
const audit = { passed: true, script_sha256: sha(fs.readFileSync(new URL(import.meta.url))), rows: test.length, train_depth: train.length, expert_and_prior_immutable: true,
  independent_training_and_inference: true, source_hashes_unchanged: true, report_sha256: sha(fs.readFileSync(path.join(root, 'report.json'))), scores: score };
if (process.argv[3]) fs.writeFileSync(process.argv[3], JSON.stringify(audit, null, 2) + '\n', { flag: 'wx' });
console.log(JSON.stringify(audit, null, 2));
