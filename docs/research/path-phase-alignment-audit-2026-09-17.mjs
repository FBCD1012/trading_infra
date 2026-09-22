// Read-only audit. Does not train models or modify live files.
// Run from the project root: node docs/research/path-phase-alignment-audit-2026-09-17.mjs
import fs from 'node:fs';
import readline from 'node:readline';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';

const base = 'artifacts/research_runs/raw_path_rust_v1_20260917_02/';
const joint = 'artifacts/research_runs/fixed_direction_path_joint_vision_20260917_01/';
const sourceHashes = {};
const hash = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
function read(path) {
  const before = fs.statSync(path), data = fs.readFileSync(path), after = fs.statSync(path);
  assert.equal(before.size, after.size, `source appended during audit: ${path}`);
  assert.equal(before.mtimeMs, after.mtimeMs, `source changed during audit: ${path}`);
  assert.equal(data.length, before.size);
  sourceHashes[path] = hash(data);
  return data.toString('utf8');
}
function parse(line) {
  const out = []; let cell = '', quoted = false;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (c === '"') {
      if (quoted && line[i + 1] === '"') { cell += '"'; i++; }
      else quoted = !quoted;
    } else if (c === ',' && !quoted) { out.push(cell); cell = ''; }
    else cell += c;
  }
  assert(!quoted, 'unterminated CSV field'); out.push(cell); return out;
}
function csv(path) {
  const lines = read(path).split('\n');
  assert.equal(lines.pop(), '', `partial final CSV record: ${path}`);
  const header = parse(lines.shift());
  return lines.filter(Boolean).map(line => {
    const row = parse(line); assert.equal(row.length, header.length);
    return Object.fromEntries(header.map((name, i) => [name, row[i]]));
  });
}
const json = path => JSON.parse(read(path));
const jsonl = path => read(path).trim().split('\n').map(JSON.parse);
const summarize = values => {
  const a = values.filter(Number.isFinite).sort((x, y) => x - y), n = a.length;
  return n ? {n, median: a[Math.floor(n * .5)], p95: a[Math.min(n - 1, Math.floor(n * .95))], max: a.at(-1)} : null;
};
const range = values => values.length ? [Math.min(...values), Math.max(...values)].map(t => new Date(t).toISOString()) : null;
const windows = jsonl(base + 'dataset.jsonl'), manifest = json(base + 'manifest.json');
assert.equal(sourceHashes[base + 'dataset.jsonl'], manifest.artifact_hashes['dataset.jsonl']);
const phases = new Map();
for (const w of windows) for (const phase of ['m2', 'm3']) {
  const p = w[phase], key = `${p.window_start_ms}:${phase}`;
  assert(!phases.has(key)); phases.set(key, p);
}
const jointEvidence = jsonl(joint + 'evidence.jsonl');
const jointWindows = new Set(jointEvidence.map(r => r.evidence.window_start_ms));
const partitions = new Map(jointEvidence.map(r => [r.evidence.window_start_ms,r.partition]));
const strikes = new Map(csv(base + 'sources/path_structure_raw_observations_v2.csv').map(r => {
  const o = JSON.parse(r.observation_json); return [o.window_start_ms, o.strike_price];
}));
assert.equal(sourceHashes[base + 'sources/path_structure_raw_observations_v2.csv'], manifest.source_hashes['path_structure_raw_observations_v2.csv'].sha256);
const tape = csv('logs/path_risk_v2_feature_tape_v1.csv'), tapeKeys = new Set();
const segments = {}, m0 = new Map(), jointRejectedWindows = new Set(), jointRejections = [];
let matched = 0, accepted = 0, rejected = 0;
function collect(name, row, p, f) {
  const s = segments[name] ??= {matched:0, accepted:0, rejected:0, rejection_reasons:{}, price_bps:[], return30_bps:[], return60_bps:[], age_ms:[], offline_age_ms:[], sigma30_bps:[], flow30:[], price_over_1bps:0, price_equal:0};
  s.matched++;
  if (!f) { s.rejected++; for (const b of JSON.parse(row.blockers_json)) s.rejection_reasons[b] = (s.rejection_reasons[b] || 0) + 1; return; }
  s.accepted++;
  const price = strikes.get(p.window_start_ms) * (1 + p.features[0] / 10000);
  const delta = Math.abs(f.current_price / price - 1) * 10000;
  s.price_bps.push(delta); s.price_over_1bps += +(delta > 1); s.price_equal += +(delta < 1e-9);
  s.return30_bps.push(Math.abs(f.price_change_bps['30'] - p.features[4]));
  s.return60_bps.push(Math.abs(f.price_change_bps['60'] - p.features[10]));
  s.age_ms.push(+row.scheduled_observation_ms - f.observation_time_ms);
  s.offline_age_ms.push(p.features[19]);
  const v = f.variation_by_horizon_secs['30'];
  if (v) {
    s.sigma30_bps.push(Math.abs(Math.sqrt(v.realized_variance) * 10000 - p.features[5]));
    s.flow30.push(Math.abs(v.aggressive_trade_imbalance - p.features[6]));
  }
}
for (const row of tape) {
  const key = `${row.window_start_ms}:${row.phase}`; assert(!tapeKeys.has(key), 'duplicate online key'); tapeKeys.add(key);
  const p = phases.get(key); if (!p) continue;
  matched++; const f = row.quality_status === 'accepted' && row.features_json ? JSON.parse(row.features_json) : null;
  if (f) accepted++; else rejected++;
  collect('all', row, p, f); collect(p.collector_protocol, row, p, f);
  if (jointWindows.has(p.window_start_ms)) {
    collect('joint_120_windows', row, p, f);
    collect(`joint_${partitions.get(p.window_start_ms)}`, row, p, f);
    if (!f) {
      jointRejectedWindows.add(p.window_start_ms);
      jointRejections.push({window_start_ms:p.window_start_ms,phase:row.phase,partition:partitions.get(p.window_start_ms),blockers:JSON.parse(row.blockers_json)});
    }
  }
  const v = Number(row.m0_remaining_volatility_bps);
  if (v > 0 && Number.isFinite(v)) {
    const values = m0.get(p.window_start_ms) ?? []; values.push(v); m0.set(p.window_start_ms, values);
  }
}
for (const s of Object.values(segments)) for (const [k, v] of Object.entries(s)) if (Array.isArray(v)) s[k] = summarize(v);
const ledger = [];
for (const path of ['logs/ten_minute_m2_future_oos_v2/m2_future_feature_ledger_v3.csv', 'logs/ten_minute_m2_future_oos_v3/m2_future_feature_ledger_v3.csv']) {
  const rows = csv(path), starts = rows.map(r => Number(r.scheduled_phase_time_ms) - (r.phase === 'm2' ? 120000 : 180000));
  ledger.push({path, rows:rows.length, range:range(starts), matched:rows.filter((r,i) => phases.has(`${starts[i]}:${r.phase}`)).length});
}

// Independent prefix reconstruction against the saved Rust feature vectors.
function features(points, strike, elapsed) {
  const prefix = points.slice(0, elapsed + 1), last = prefix.at(-1), price = last.reference_price;
  const returns = ps => ps.slice(1).map((p,i) => Math.log(p.reference_price / ps[i].reference_price) * 10000);
  const rr = returns(prefix), variation = rr.reduce((s,r) => s + Math.abs(r), 0);
  const prices = prefix.map(p => p.reference_price);
  const x = [(price / strike - 1) * 10000, (Math.max(...prices) - Math.min(...prices)) / price * 10000,
    variation > 0 ? Math.abs(Math.log(price / prefix[0].reference_price)) * 10000 / variation : 0,
    Math.sqrt(rr.reduce((s,r) => s+r*r,0))];
  for (const h of [30,60]) {
    const ps = prefix.slice(-h-1), rs = returns(ps), flow = ps.slice(1);
    const b = flow.reduce((s,p) => s+p.aggressive_buy_notional,0), a = flow.reduce((s,p) => s+p.aggressive_sell_notional,0), total = b+a;
    x.push((price/ps[0].reference_price-1)*10000, Math.sqrt(rs.reduce((s,r) => s+r*r,0)), total>0?(b-a)/total:0,
      Math.log1p(total), Math.log1p(flow.reduce((s,p) => s+p.trade_count,0)), Math.log1p(Math.max(...flow.map(p => p.max_trade_notional))));
  }
  const flow = prefix.slice(1), b = flow.reduce((s,p) => s+p.aggressive_buy_notional,0), a = flow.reduce((s,p) => s+p.aggressive_sell_notional,0);
  x.push(b+a>0?b/(b+a):.5, Math.log1p(b+a), Math.log1p(flow.reduce((s,p) => s+p.trade_count,0)), last.source_age_ms);
  return x;
}
const trajectory = base + 'sources/path_structure_raw_trajectories_v2.csv', before = fs.statSync(trajectory), digest = crypto.createHash('sha256');
const stream = fs.createReadStream(trajectory); stream.on('data', b => digest.update(b));
const prefixes = new Map(), completed = new Set(), availabilityFields = new Set();
let rebuiltPhases = 0, maxFeatureDelta = 0, phasePointsMissingReceiveClock = 0, phasePoints = 0, inconsistentSourceAge = 0, rowCount = 0;
for await (const line of readline.createInterface({input:stream, crlfDelay:Infinity})) {
  if (rowCount++ === 0) continue;
  const r = parse(line); assert.equal(r.length,4); const p = JSON.parse(r[3]);
  const key = `${p.window_start_ms}:m2`; if (!phases.has(key)) continue;
  const offset = (p.second_ms-p.window_start_ms)/1000;
  if (offset < 0 || offset > 180) continue;
  for (const k of Object.keys(p)) if (/receive|recorded|persisted|computed|available/.test(k)) availabilityFields.add(k);
  if (p.source_age_ms !== p.second_ms-p.as_of_ms) inconsistentSourceAge++;
  if ([120,180].includes(offset)) { phasePoints++; if (!Object.keys(p).some(k=>/receive|recorded|persisted|available/.test(k))) phasePointsMissingReceiveClock++; }
  if (completed.has(p.event_id)) continue;
  const ps = prefixes.get(p.event_id) ?? []; ps.push(p); prefixes.set(p.event_id,ps);
  if (offset === 180) {
    ps.sort((a,b)=>a.second_ms-b.second_ms);
    assert.equal(ps.length,181); ps.forEach((p,i)=>assert.equal(p.second_ms,p.window_start_ms+i*1000));
    for (const [phase,elapsed] of [['m2',120],['m3',180]]) {
      const expected = phases.get(`${p.window_start_ms}:${phase}`).features, actual = features(ps,strikes.get(p.window_start_ms),elapsed);
      assert.equal(expected.length,actual.length);
      actual.forEach((v,i)=>{assert(Number.isFinite(v)); maxFeatureDelta=Math.max(maxFeatureDelta,Math.abs(v-expected[i]));}); rebuiltPhases++;
    }
    prefixes.delete(p.event_id); completed.add(p.event_id);
  }
}
sourceHashes[trajectory] = digest.digest('hex'); assert.equal(sourceHashes[trajectory],manifest.source_hashes['path_structure_raw_trajectories_v2.csv'].sha256);
assert.equal(before.size,fs.statSync(trajectory).size); assert.equal(rebuiltPhases,phases.size); assert(maxFeatureDelta<1e-9);
const model = json(joint+'model.json');
const output = {schema_version:'path_phase_alignment_audit.v1',created_at:new Date().toISOString(),read_only:true,
  dataset:{windows:windows.length,phases:phases.size,range:range(windows.map(w=>w.m2.window_start_ms)),source_tier:manifest.source_tier},
  online_tape:{rows:tape.length,range:range(tape.map(r=>+r.window_start_ms)),matched,accepted,rejected,segments},
  joint_online_gate_disagreement:{affected_windows:jointRejectedWindows.size,phase_rejections:jointRejections},
  original_direction_ledgers:ledger,independent_feature_reconstruction:{rebuilt_phases:rebuiltPhases,max_abs_delta:maxFeatureDelta,phase_points:phasePoints,missing_receive_clock:phasePointsMissingReceiveClock,availability_fields:[...availabilityFields],inconsistent_source_age:inconsistentSourceAge},
  m0_tape_candidate:{joint_windows_with_value:[...jointWindows].filter(t=>m0.has(t)).length,paired_windows_with_conflicting_values:[...m0.values()].filter(v=>v.length===2&&v[0]!==v[1]).length,not_proven_original_m2_anchor:true},
  frozen_models:[model.m2.model_version,model.m3.model_version],source_hashes:sourceHashes,
  limitations:['Online comparison uses the older Path Risk V2 feature tape, not a captured online RAW20-vector; complete same-contract online equality remains unproven.',
    'Tick variation and second-close variation have different definitions; their delta is not a corruption count.',
    'Feature tape scheduled time and last-trade event time are not collector receive/persist times.',
    'Current RAW code delays point finalization10s; historical unversioned builds cannot be attributed exact timing from these rows.',
    'This audit does not determine the cause of joint Loss, change or train models, or assess current live collector health.']};
console.log(JSON.stringify(output,null,2));
