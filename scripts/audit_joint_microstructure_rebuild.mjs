import fs from 'node:fs';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
const [datasetDir, modelDir, mode] = process.argv.slice(2);
assert(mode === undefined || mode === '--daily-prefix');
const read = p => JSON.parse(fs.readFileSync(p, 'utf8'));
const hash = p => crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
const rows = read(`${datasetDir}/dataset.json`);
const report = read(`${modelDir}/report.json`);
const splits = read(`${modelDir}/splits.json`);
const predictions = read(`${modelDir}/predictions.json`);
assert.equal(hash(`${datasetDir}/dataset.json`), report.dataset_sha256);
assert.equal(hash(`${modelDir}/predictions.json`), report.predictions_sha256);
const groups = ['train','tuning','calibration','test'];
const ids = [...groups.flatMap(k => splits[k]), ...splits.purged];
const expected = mode === '--daily-prefix' ? splits.test.at(-1)+1 : rows.length;
assert.equal(new Set(ids).size, expected);
assert.equal(ids.length, expected);
assert.deepEqual([...ids].sort((a,b)=>a-b),Array.from({length:expected},(_,i)=>i));
if(mode === '--daily-prefix') {
  const day=Math.floor(rows[splits.test[0]].window_start_ms/86400000);
  assert(splits.test.every(i=>Math.floor(rows[i].window_start_ms/86400000)===day));
  assert(splits.tuning.every(i=>Math.floor(rows[i].window_start_ms/86400000)===day-2));
  assert(splits.calibration.every(i=>Math.floor(rows[i].window_start_ms/86400000)===day-1));
  assert(splits.train.every(i=>Math.floor(rows[i].window_start_ms/86400000)<day-2));
  for(const model of ['rebuilt_joint','rebuilt_trade','rebuilt_wall','rebuilt_trade_wall']) {
    const artifact=read(`${modelDir}/${model}.json`);
    assert(artifact.trained_through_ms<rows[splits.tuning[0]].window_start_ms);
    assert(artifact.selected_through_ms<rows[splits.calibration[0]].window_start_ms);
    assert(artifact.calibrated_through_ms<rows[splits.test[0]].window_start_ms);
  }
}
for (let i=0;i<3;i++) assert(rows[splits[groups[i]].at(-1)].target_ms < rows[splits[groups[i+1]][0]].window_start_ms);
assert.equal(predictions.length,splits.test.length);
for (const [j,p] of predictions.entries()) {
  const r=rows[splits.test[j]];
  assert.equal(p.window_start_ms,r.window_start_ms);
  assert.equal(p.outcome,r.outcome);
  assert.equal(p.frozen_joint[0],r.frozen_joint_probability);
}
const results=[];
for (const entry of report.results) {
  let ll=0,brier=0,upBrier=0,wins=0,pairs=0;
  const bins=Array.from({length:10},()=>[0,0,0]);
  for (const r of predictions) {
    const p=r[entry.model],y=r.outcome;
    assert(p.every(v=>Number.isFinite(v)&&v>=0&&v<=1));
    assert(Math.abs(p.reduce((a,b)=>a+b,0)-1)<1e-8);
    ll-=Math.log(Math.max(p[y],1e-15));
    brier+=p.reduce((s,v,k)=>s+(v-Number(k===y))**2,0);
    upBrier+=(p[0]-Number(y===0))**2;
    const bin=bins[Math.min(9,Math.floor(p[0]*10))];
    bin[0]++; bin[1]+=p[0]; bin[2]+=Number(y===0);
    if(y===0) for(const s of predictions.filter(s=>s.outcome!==0)) {
      wins+=p[0]>s[entry.model][0]?1:p[0]===s[entry.model][0]?0.5:0;pairs++;
    }
  }
  const n=predictions.length;
  const metrics={log_loss:ll/n,brier_three_class:brier/n,up_brier:upBrier/n,up_auc:wins/pairs,up_ece_10_bins:bins.reduce((s,b)=>s+Math.abs(b[1]-b[2]),0)/n};
  for(const [k,v] of Object.entries(metrics)) assert(Math.abs(v-entry.test[k])<1e-12,`${entry.model}:${k}`);
  results.push({model:entry.model,...metrics});
}
console.log(JSON.stringify({audit:'PASS',rows:rows.length,split_counts:Object.fromEntries(Object.entries(splits).map(([k,v])=>[k,v.length])),test_start:new Date(predictions[0].window_start_ms).toISOString(),test_end:new Date(predictions.at(-1).target_ms).toISOString(),results},null,2));
