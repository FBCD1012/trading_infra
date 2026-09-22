"""Read immutable compute-tail evidence; never join tasks by nearby timestamps."""
import argparse
import gzip
import json
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument('directory', type=Path)
parser.add_argument('--output', type=Path)
args = parser.parse_args()
root = args.directory
report = json.loads((root / 'report.json').read_text())
maxima = {}
slow = []
failed = []
counts = {}
for path in sorted((root / 'logs/observability').glob('*jsonl*')):
    with (gzip.open(path, 'rt') if path.suffix == '.gz' else path.open()) as stream:
        for line in stream:
            event = json.loads(line)
            code = event.get('event_code')
            counts[code] = counts.get(code, 0) + 1
            fields = event.get('fields', {})
            if code == 'worker.task_slow':
                slow.append({key: event.get(key) for key in
                             ('timestamp', 'session_id', 'run_id', 'pid', 'service')} | fields)
            if code == 'worker.task_failed':
                failed.append({key: event.get(key) for key in
                               ('timestamp', 'session_id', 'run_id', 'pid', 'service')} | fields)
            if code in ('liquidity.analysis.queue_state', 'liquidity.wall_publication.queue_state'):
                metrics = fields.get('metrics', {})
                if isinstance(metrics, str):
                    metrics = json.loads(metrics)
                task = metrics.get('max_task')
                if task and task['wall_us'] > maxima.get(code, {}).get('wall_us', -1):
                    maxima[code] = {
                        'sample_timestamp': event['timestamp'],
                        'session_id': event.get('session_id'),
                        'run_id': event.get('run_id'), 'pid': event.get('pid'),
                        'worker_instance_id': metrics.get('worker_instance_id'), **task}

def ranked_leaf_stages(task):
    trace = task.get('task_trace') or {}
    stages = trace.get('stages') or []
    parents = {s['parent_id'] for s in stages if s['parent_id'] is not None}
    return sorted([s for s in stages if s['id'] not in parents], key=lambda s: s['wall_us'], reverse=True)

output = {'report': {key: report.get(key) for key in ('session', 'status', 'observed_s', 'binary_sha256', 'config_sha256', 'exits')},
          'max_retained_tasks': maxima, 'slow_tasks': slow, 'failed_tasks': failed, 'event_counts': counts,
          'limits': 'Retained maxima are sampled before exit; slow WARN writer loss is separately observable. CPU deficit does not prove a lock or scheduler cause.'}
for task in maxima.values():
    task['ranked_leaf_stages'] = ranked_leaf_stages(task)
for task in slow:
    task['ranked_leaf_stages'] = ranked_leaf_stages(task)
for task in failed:
    task['ranked_leaf_stages'] = ranked_leaf_stages(task)
if args.output:
    with args.output.open('x') as stream:
        json.dump(output, stream, ensure_ascii=False, indent=2)
    compact = {'report': output['report'], 'slow_tasks': len(slow), 'failed_tasks': len(failed), 'maxima': {
        name: {key: task.get(key) for key in ('task_id', 'kind', 'wall_us', 'thread_cpu_us', 'queue_wait_us', 'trace_available')}
        for name, task in maxima.items()}}
    compact['top_leaf'] = {name: task['ranked_leaf_stages'][:3] for name, task in maxima.items()}
    print(json.dumps(compact, ensure_ascii=False, indent=2))
else:
    print(json.dumps(output, ensure_ascii=False, indent=2))
