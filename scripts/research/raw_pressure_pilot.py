"""Descriptive matched RAW pilot; no fitting, trading or live network access."""
import argparse
import collections
import csv
import hashlib
import json
import math
import random
import statistics
from pathlib import Path


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def classify(points):
    """All grouping/matching features use points <=180, never future outcomes."""
    phase = points[180]
    direction = 1 if phase['signed_distance_to_strike_bps'] > 0 else -1
    if phase['signed_distance_to_strike_bps'] == 0:
        return None
    before = points[121:151]
    recent = points[151:181]
    def pressure(rows):
        buys = sum(p['aggressive_buy_notional'] for p in rows)
        sells = sum(p['aggressive_sell_notional'] for p in rows)
        return direction * (buys - sells), buys + sells
    net0, total0 = pressure(before)
    net1, total1 = pressure(recent)
    if net0 <= 0 or net1 <= net0 or total0 <= 0 or total1 <= 0:
        return None
    r0 = direction * (points[150]['reference_price'] / points[120]['reference_price'] - 1) * 10000
    r1 = direction * (phase['reference_price'] / points[150]['reference_price'] - 1) * 10000
    if r0 <= 0:
        return None
    return {'direction': direction, 'group': 'enhanced' if r1 >= r0 else 'decayed',
            'previous_return_bps': r0, 'recent_return_bps': r1,
            'pressure_growth_log': math.log(net1 / net0),
            'recent_imbalance': net1 / total1}


def outcomes(points, direction, volatility):
    entry = points[180]['reference_price']
    signed = [direction * (p['reference_price'] / entry - 1) * 10000 for p in points[181:]]
    risk = next((i for i, x in enumerate(signed) if x <= -volatility), None)
    target = next((i for i, x in enumerate(signed) if x >= volatility), None)
    # The observed second grid cannot establish subsecond crossing order.
    hit = 'timeout' if risk is None and target is None else (
        'risk_first' if risk is not None and (target is None or risk < target) else 'target_first')
    return {'mae_bps': max(0, -min(signed)), 'mfe_bps': max(0, max(signed)),
            'mae_scaled': max(0, -min(signed)) / volatility,
            'terminal_against_entry': int(signed[-1] < 0),
            'terminal_crossed_t0': int(direction * points[-1]['signed_distance_to_strike_bps'] < 0),
            'risk_first': int(hit == 'risk_first'), 'target_first': int(hit == 'target_first'),
            'timeout': int(hit == 'timeout')}


def mean(rows, key):
    return statistics.mean(r[key] for r in rows) if rows else None


def summarize(rows):
    keys = ['mae_bps', 'mae_scaled', 'terminal_against_entry', 'terminal_crossed_t0',
            'risk_first', 'target_first', 'timeout']
    return {'windows': len(rows), **{key: mean(rows, key) for key in keys}}


def match(rows):
    """Outcome-blind greedy matching, no replacement; same split/build/direction."""
    enhanced = [r for r in rows if r['group'] == 'enhanced']
    decayed = sorted((r for r in rows if r['group'] == 'decayed'), key=lambda r: r['start'])
    used = set()
    pairs = []
    for a in decayed:
        candidates = []
        for b in enhanced:
            if b['event_id'] in used or a['direction'] != b['direction'] or a['build'] != b['build']:
                continue
            differences = [abs(math.log(a['volatility'] / b['volatility'])),
                abs(a['position_scaled'] - b['position_scaled']),
                abs(a['previous_return_scaled'] - b['previous_return_scaled']),
                abs(a['recent_imbalance'] - b['recent_imbalance'])]
            calipers = [.35, .5, .5, .25]
            if all(d <= c for d, c in zip(differences, calipers)):
                candidates.append((sum((d / c) ** 2 for d, c in zip(differences, calipers)), b['event_id'], b))
        if candidates:
            b = min(candidates, key=lambda x: (x[0], x[1]))[2]
            used.add(b['event_id'])
            pairs.append((a, b))
    return pairs


def intervals(pairs, key):
    """UTC-day block bootstrap retains pairs; exploratory intervals, not causal proof."""
    if len(pairs) < 2:
        return None
    # A cross-day pair belongs to two dependent day clusters. A one-sided
    # day bootstrap would understate uncertainty, so do not report that CI.
    if any(a['start'] // 86400000 != b['start'] // 86400000 for a, b in pairs):
        return None
    by_day = collections.defaultdict(list)
    for a, b in pairs:
        by_day[a['start'] // 86400000].append(a[key] - b[key])
    if len(by_day) < 2:
        return None
    blocks = list(by_day.values())
    rng = random.Random(20260918)
    estimates = []
    for _ in range(2000):
        values = [v for _ in blocks for v in rng.choice(blocks)]
        estimates.append(statistics.mean(values))
    estimates.sort()
    return [estimates[49], estimates[1949]]


def self_test():
    points = [{'reference_price': 100., 'signed_distance_to_strike_bps': 1.,
               'aggressive_buy_notional': 1., 'aggressive_sell_notional': 0.} for _ in range(601)]
    points[150]['reference_price'] = 101.
    points[180]['reference_price'] = 101.5
    for p in points[151:181]:
        p['aggressive_buy_notional'] = 2.
    assert classify(points)['group'] == 'decayed'
    points[180]['reference_price'] = 103.
    assert classify(points)['group'] == 'enhanced'
    baseline = classify(points)
    points[400]['reference_price'] = .01
    assert classify(points) == baseline  # future does not change grouping
    points[181]['reference_price'] = 104.
    points[182]['reference_price'] = 90.
    assert outcomes(points, 1, 5.)['target_first'] == 1
    assert outcomes(points, -1, 5.)['risk_first'] == 1
    for p in points:
        p['reference_price'] = 100.
    assert outcomes(points, 1, 5.)['timeout'] == 1
    assert intervals([({'start': 0, 'x': 1}, {'start': 86400000, 'x': 0})] * 2, 'x') is None


def run(source):
    self_test()
    manifest = json.loads((source / 'manifest.json').read_text())
    dataset_path = source / 'dataset.jsonl'
    assert digest(dataset_path) == manifest['artifact_hashes']['dataset.jsonl']
    windows = [json.loads(line) for line in dataset_path.open()]
    assert len(windows) == len({w['event_id'] for w in windows})
    indexed = {w['event_id']: w for w in windows}
    trajectory_path = source / 'sources/path_structure_raw_trajectories_v2.csv'
    assert digest(trajectory_path) == manifest['source_hashes'][trajectory_path.name]['sha256']
    points = collections.defaultdict(dict)
    duplicates = conflicts = 0
    with trajectory_path.open(newline='') as f:
        for r in csv.DictReader(f):
            if r['event_id'] not in indexed:
                continue
            p = json.loads(r['trajectory_json'])
            second = (p['second_ms'] - p['window_start_ms']) // 1000
            if second in points[p['event_id']]:
                duplicates += 1
                conflicts += int(points[p['event_id']][second] != p)
            points[p['event_id']][second] = p
    assert conflicts == 0, 'conflicting duplicate points'
    rejects = collections.Counter()
    records = []
    for w in windows:
        grid = points[w['event_id']]
        if set(grid) != set(range(601)):
            rejects['incomplete_grid'] += 1
            continue
        trajectory = [grid[i] for i in range(601)]
        if not all(p['valid'] and p['sequence_continuous'] for p in trajectory):
            rejects['invalid_or_discontinuous'] += 1
            continue
        row = classify(trajectory)
        if row is None:
            rejects['not_pressure_enhancing_or_previous_push_positive'] += 1
            continue
        features = w['m3']['features']
        volatility = features[3]
        if not math.isfinite(volatility) or volatility <= 0:
            rejects['invalid_volatility'] += 1
            continue
        assert abs(features[0] - trajectory[180]['signed_distance_to_strike_bps']) < 1e-8
        price = trajectory[180]['reference_price']
        assert abs(max(0., max((p['reference_price'] / price - 1) * 10000
                    for p in trajectory[181:])) - w['m3']['up_bps']) < 1e-7
        assert abs(max(0., max((1 - p['reference_price'] / price) * 10000
                    for p in trajectory[181:])) - w['m3']['down_bps']) < 1e-7
        row.update(event_id=w['event_id'], start=w['m3']['window_start_ms'], split=w['split'],
                   build=(w['m3']['collector_protocol'], w['m3']['collector_build_sha']),
                   volatility=volatility,
                   position_scaled=abs(features[0]) / volatility,
                   previous_return_scaled=row['previous_return_bps'] / volatility)
        row.update(outcomes(trajectory, row['direction'], volatility))
        records.append(row)
    results = {}
    for split in ['train', 'validation', 'test']:
        selected = [r for r in records if r['split'] == split]
        pairs = match(selected)
        a, b = [p[0] for p in pairs], [p[1] for p in pairs]
        metrics = ['mae_bps', 'mae_scaled', 'terminal_against_entry', 'terminal_crossed_t0', 'risk_first']
        results[split] = {
            'eligible': dict(collections.Counter(r['group'] for r in selected)),
            'matched_pairs': len(pairs), 'decayed': summarize(a), 'enhanced': summarize(b),
            'difference_decayed_minus_enhanced': {k: mean(a, k) - mean(b, k) if a else None for k in metrics},
            'day_block_bootstrap_95_intervals': {k: intervals(pairs, k) for k in metrics},
            'daily_pair_counts': dict(collections.Counter(str(p[0]['start'] // 86400000) for p in pairs)),
            'cross_day_pairs': sum(x['start'] // 86400000 != y['start'] // 86400000 for x, y in pairs),
            'pairs': [{'decayed': x['event_id'], 'enhanced': y['event_id']} for x, y in pairs],
        }
    return {'schema_version': 'raw_pressure_pilot.v1', 'research_only': True, 'actionable': False,
            'source': str(source), 'dataset_sha256': digest(dataset_path),
            'trajectory_sha256': manifest['source_hashes'][trajectory_path.name]['sha256'],
            'dataset_windows': len(windows), 'splits': dict(collections.Counter(w['split'] for w in windows)),
            'duplicate_points': duplicates, 'conflicting_points': conflicts,
            'rejections': dict(rejects), 'eligible_windows': len(records), 'results': results,
            'definition': {'phase_seconds': 180, 'pressure': 'same-direction net aggressive notional, recent 30s versus preceding 30s; both positive and recent greater',
                'response': 'preceding 30s aligned return >0; recent aligned return >=preceding is enhanced, otherwise decayed',
                'matching': 'same split, collector protocol/build and direction; without replacement, chronological decayed first',
                'calipers': {'log_volatility_ratio': .35, 'position_over_volatility': .5,
                    'previous_return_over_volatility': .5, 'recent_flow_imbalance': .25},
                'volatility': 'prefix_volatility_bps from frozen m3 features',
                'barriers': 'symmetric +/- one current prefix_volatility_bps from 180s entry, expiry at 600s',
                'primary_outcome': 'maximum adverse excursion divided by current prefix volatility',
                'reversal': 'terminal price against the observed direction, relative to 180s entry; T0-crossing reported separately'},
            'records': records,
            'caveats': ['Descriptive observational comparison, not causal identification or trading backtest.',
                'Same frozen dataset previously used for model research: temporal test is not pristine prospective OOS.',
                'Direction is observed T0-to-180s price direction, not an M2/M3 probability.',
                'Second-grid outcomes cannot determine subsecond extremes or crossing order.',
                'No fees, slippage, mark price, margin or liquidation modeling.',
                'Only full valid grids admitted; selection bias and legacy collector provenance remain.',
                'Matching does not control all confounders or exact M2/M3 probability; pressure growth is not exactly matched.',
                'Cross-day pairs do not receive one-sided day-bootstrap intervals; sparse pairs are descriptive only.',
                'No order-book features: this tests trade-pressure and price-response proxies only.']}


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    result = run(args.source)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps({k: v for k, v in result.items() if k != 'records'}, ensure_ascii=False, indent=2))
