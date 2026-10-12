#!/usr/bin/env python3
"""Measure ordinary Final canvas jobs to GPU completion, not export/presentation.
Explicit execution only. Reuses the existing bounded child/RSS runner.
"""
import argparse
import copy
import json
import math
from pathlib import Path
import platform

from measure import measure, metadata
from prepare import HERE, inventory, require_quiet_receipt, save, sha
from report import summary


def number(value):
    return type(value) in (int, float) and math.isfinite(value) and value >= 0


def reduce(result, spec, memory_cap):
    """Every declared slot remains visible; invalid/missing data is UNMET."""
    records = result.get('all_records', [])
    if not isinstance(records, list) or len(records) > 64 or any(not isinstance(r, dict) for r in records):
        records = []
        malformed = True
    else:
        malformed = False
    attempts = [r for r in records if r.get('event') == 'preview']
    issues = []
    if malformed: issues.append('malformed_receipt')
    if result.get('exit') != 0 or result.get('timeout') is not False: issues.append('process_failure_or_timeout')
    if result.get('diagnostic_logs_exceeded'): issues.append('diagnostic_log_bound')
    if not number(result.get('time_maximum_rss_bytes')) or not result.get('time_maximum_rss_bytes'):
        issues.append('missing_process_peak_rss')
    if [r.get('index') for r in attempts] != list(range(11)): issues.append('missing_duplicate_or_unordered_attempt')
    if not any(r.get('event') == 'metal' and r.get('name') and r.get('registry_id') for r in records):
        issues.append('missing_actual_metal_device')
    endings = [r for r in records if r.get('event') == 'finished']
    if len(endings) != 1 or endings[0].get('attempts') != 11 or endings[0].get('failures') != 0:
        issues.append('missing_or_failed_completion')
    seen_requests, seen_images, outcomes = set(), set(), []
    for index in range(11):
        matches = [r for r in attempts if type(r.get('index')) is int and r['index'] == index]
        problems = []
        item = matches[0] if len(matches) == 1 else {}
        if len(matches) != 1: problems.append('missing_or_duplicate_attempt')
        if item.get('attempted') is not True: problems.append('not_attempted')
        if item.get('kind') != ('cold' if index == 0 else 'warm') or item.get('altitude_deg') != spec['altitudes'][index]:
            problems.append('different_declared_transition')
        if item.get('state') != 'gpu_complete' or item.get('endpoint') != 'gpu_complete_canvas_texture':
            problems.append('not_gpu_complete_canvas')
        if item.get('command_buffer_completed') is not True or item.get('completion_marker') != 'one_pixel_blit':
            problems.append('missing_gpu_completion')
        marker = item.get('marker_bgra')
        if not isinstance(marker, list) or len(marker) != 4 or any(type(x) is not int or not 0 <= x <= 255 for x in marker):
            problems.append('missing_texture_readback_marker')
        report = item.get('last_report')
        report = report if isinstance(report, dict) else {}
        images = report.get('images')
        image = images[0] if isinstance(images, list) and len(images) == 1 and isinstance(images[0], dict) else {}
        if report.get('stale') is not False: problems.append('stale_or_missing_scene')
        if (report.get('target_width'), report.get('target_height')) != (spec['width'], spec['height']):
            problems.append('wrong_canvas_dimensions')
        if (image.get('width'), image.get('height')) != (spec['width'], spec['height']): problems.append('scaled_retained_image')
        request, identity = image.get('origin_request_id'), image.get('image_identity')
        if not isinstance(request, str) or not request or request != image.get('current_request_id') or request != item.get('origin_request_id'):
            problems.append('missing_or_mismatched_origin')
        elif request in seen_requests: problems.append('repeated_originating_request')
        else: seen_requests.add(request)
        if type(identity) is not int or identity <= 0 or identity != item.get('image_identity'):
            problems.append('missing_image_identity')
        elif identity in seen_images: problems.append('repeated_immutable_image')
        else: seen_images.add(identity)
        if (image.get('layer_id') != spec['layer'] or image.get('current_request_image') is not True
            or image.get('requested_quality') != 'final' or image.get('image_quality') != 'final' or image.get('stage') != 'ready'):
            problems.append('not_current_final_image')
        counts = (image.get('cpu_nodes'), image.get('metal_nodes'))
        if not all(type(x) is int and x >= 0 for x in counts) or sum(counts) <= 0: problems.append('no_numeric_execution')
        timings = image.get('timings')
        if not isinstance(timings, dict) or timings.get('saturated') is not False: problems.append('missing_or_saturated_timings')
        elif not all(number(timings.get(k)) for k in ('source_ns', 'crop_ns', 'node_wall_ns', 'cpu_ns',
                                                     'upload_ns', 'gpu_ns', 'readback_ns', 'warp_ns')):
            problems.append('missing_worker_stage_timings')
        if not all(number(image.get(k)) for k in ('request_age_ns', 'queue_ns', 'prepare_ns', 'worker_ns')):
            problems.append('missing_request_stages')
        if not all(number(item.get(k)) for k in ('scene_query_total_ns', 'render_submit_total_ns')):
            problems.append('missing_canvas_stage_timings')
        limit, live, high = (report.get(k) for k in ('ledger_limit_bytes', 'ledger_live_bytes', 'ledger_high_water_bytes'))
        if not all(type(x) is int and x >= 0 for x in (limit, live, high)) or not (0 < limit <= min(512 << 20, memory_cap) and live <= high <= limit):
            problems.append('invalid_or_increased_process_budget')
        elapsed, lower, upper = (item.get(k) for k in ('elapsed_seconds', 'request_to_gpu_lower_seconds', 'request_to_gpu_upper_seconds'))
        if not all(number(x) for x in (elapsed, lower, upper)) or lower > upper:
            problems.append('missing_or_invalid_clock_interval')
        # The full edit/first-draw span includes more than Rust's request age.
        # Use the larger conservative value, never subtract instrumentation.
        bound = max(elapsed, upper) if all(number(x) for x in (elapsed, upper)) else None
        outcomes.append({'index': index, 'kind': 'cold' if index == 0 else 'warm',
                         'status': 'GPU_COMPLETE' if not problems else 'UNMET',
                         'unmet': problems, 'conservative_seconds': bound, 'raw_attempt': item})
    complete = not issues and all(o['status'] == 'GPU_COMPLETE' for o in outcomes)
    warm = summary([o['conservative_seconds'] for o in outcomes[1:] if o['status'] == 'GPU_COMPLETE'])
    target = ('PASS' if complete and warm['p95_seconds'] <= 2 else 'UNMET') if spec['width'] == 2048 else 'NOT_APPLICABLE_512'
    return {'complete': complete, 'unmet': issues, 'outcomes': outcomes, 'warm_conservative': warm,
            'target_status': target, 'endpoint': 'gpu_complete_canvas_texture',
            'limitations': 'Actual shared canvas jobs and same-queue GPU completion; no drawable, WindowServer presentation or UI-event latency claim. Hard integrity/memory/cancel and separate native behavior checks remain.'}


def expected_final(project, spec):
    result = copy.deepcopy(project)
    matches = [layer for layer in result['layers'] if layer['id'] == spec['layer']]
    if len(matches) != 1: raise ValueError('expected one root terrain workload layer')
    nodes = matches[0]['document']['pipeline']['nodes']
    for wanted in spec['nodes']:
        hits = [n for n in nodes if n['id'] == wanted]
        if len(hits) != 1 or hits[0]['operation'][spec['parameter']] != spec['altitudes'][0]:
            raise ValueError('declared cold parameter mismatch')
        hits[0]['operation'][spec['parameter']] = spec['altitudes'][-1]
    return result


def read_json(path, limit=16 << 20):
    if path.stat().st_size > limit: raise ValueError('JSON exceeds input bound')
    return json.loads(path.read_text())


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--preparation', type=Path, required=True)
    p.add_argument('--helper', type=Path, required=True); p.add_argument('--helper-sha256', required=True)
    p.add_argument('--artifact-receipt', type=Path, required=True)
    p.add_argument('--quiet-receipt', type=Path, required=True)
    p.add_argument('--out', type=Path, required=True); p.add_argument('--execute', action='store_true')
    a = p.parse_args()
    if not a.execute: raise SystemExit('No preview executed; --execute requires the exclusive slot.')
    if platform.system() != 'Darwin': raise ValueError('macOS Metal/time/ps runner only')
    quiet = require_quiet_receipt(read_json(a.quiet_receipt))
    artifact = read_json(a.artifact_receipt)
    if artifact.get('swift_profile') != 'Release' or artifact.get('rust_profile') != 'Release':
        raise ValueError('accepted Swift and Rust Release provenance required')
    if sha(a.helper) != a.helper_sha256: raise ValueError('helper hash mismatch')
    manifest_path = HERE/'workloads/manifest.json'
    manifest, prepared = read_json(manifest_path), read_json(a.preparation)
    if (prepared.get('status') != 'PREPARED_NOT_QUALIFIED' or prepared.get('spec_sha256') != sha(manifest_path)
        or prepared.get('helper_sha256') != sha(a.helper) or prepared.get('artifact_receipt_sha256') != sha(a.artifact_receipt)):
        raise ValueError('setup and measurement definitions/artifacts differ')
    maps = prepared['maps']
    if [m['id'] for m in maps] != [w['id'] for w in manifest['workloads']] or len(maps) != 4:
        raise ValueError('all four frozen workloads required exactly once')
    if manifest['output_lattices'] != [[512, 320], [2048, 1280]]: raise ValueError('declared lattices changed')
    altitudes = [manifest['native_attempts']['cold']['altitude_deg']] + [x['altitude_deg'] for x in manifest['native_attempts']['warm']]
    if altitudes != list(range(45, 56)): raise ValueError('declared transitions changed')
    for m, w in zip(maps, manifest['workloads']):
        if m['spec'] != w or inventory(Path(m['package'])) != m['inventory']: raise ValueError('prepared package/spec changed')
    a.out.mkdir(parents=True, exist_ok=False)
    report = {'status': 'RUNNING', 'route': 'shared_canvas_gpu_complete', 'artifact': artifact,
              'artifact_receipt_sha256': sha(a.artifact_receipt), 'preparation_sha256': sha(a.preparation),
              'quiet_receipt': quiet, 'quiet_receipt_sha256': sha(a.quiet_receipt),
              'helper_sha256': sha(a.helper), 'runner_sha256': sha(__file__),
              'shared_process_runner_sha256': sha(HERE/'measure.py'), 'cohorts': []}
    for m in maps:
        for width, height in manifest['output_lattices']:
            spec = {'package': m['package'], 'layer': m['terrain_layer'], 'width': width, 'height': height,
                    'extent': m['spec']['display_extent'], 'nodes': m['spec']['warm_edit']['node_ids'],
                    'parameter': m['spec']['warm_edit']['parameter_key'], 'altitudes': altitudes}
            name = f"{m['id']}-{width}"
            report['cohorts'].append({'name': name, 'spec': spec, 'status': 'UNMET', 'reason': 'not_attempted'})
    save(a.out/'report.json', report)
    commands = [['/usr/bin/sw_vers'], ['/usr/sbin/sysctl', 'hw.model', 'hw.memsize', 'machdep.cpu.brand_string'],
                ['/usr/sbin/system_profiler', 'SPHardwareDataType', 'SPDisplaysDataType', '-json'],
                ['/usr/bin/pmset', '-g', 'batt'], ['/usr/bin/pmset', '-g', 'therm'], ['/bin/ps', '-axo', 'pid,pcpu,comm']]
    try:
        report['before'] = [metadata(c) for c in commands]
        ram = metadata(['/usr/sbin/sysctl', '-n', 'hw.memsize']); report['physical_ram_receipt'] = ram
        physical_ram = int(ram['stdout'].strip())
        if ram['exit'] or physical_ram <= 0: raise ValueError('physical RAM unavailable')
        cap = min(2 << 30, physical_ram//4)
        for cohort in report['cohorts']:
            spec = cohort['spec']; name = cohort['name']
            m = next(m for m in maps if m['terrain_layer'] == spec['layer'])
            cohort['reason'] = 'attempted'
            save(a.out/'report.json', report)
            try:
                config = a.out/(name+'.json'); save(config, spec)
                child = measure(a.helper.resolve(), config.resolve(), a.out/name, cap, mode='preview')
                cohort['process'] = child
                cohort['analysis'] = reduce(child, spec, cap)
                if inventory(Path(spec['package'])) != m['inventory']:
                    cohort['analysis']['complete'] = False
                    cohort['analysis']['unmet'].append('source_package_mutated')
                job = a.out/name/'job'
                if (read_json(job/'project-before.json', 1 << 20) != m['project']
                    or read_json(job/'project-after.json', 1 << 20) != expected_final(m['project'], spec)):
                    cohort['analysis']['complete'] = False
                    cohort['analysis']['unmet'].append('unexpected_in_memory_project_change')
                cohort['status'] = 'RECORDED' if cohort['analysis']['complete'] else 'UNMET'
                if not cohort['analysis']['complete'] and spec['width'] == 2048:
                    cohort['analysis']['target_status'] = 'UNMET'
            except Exception as error:
                cohort['status'] = 'UNMET'; cohort['reason'] = str(error)
                if 'analysis' in cohort:
                    cohort['analysis']['complete'] = False
                    cohort['analysis']['unmet'].append('receipt_or_project_validation_failed')
                    if spec['width'] == 2048: cohort['analysis']['target_status'] = 'UNMET'
            save(a.out/'report.json', report)
        report['after'] = [metadata(c) for c in commands[-3:]]
        report['status'] = ('PREVIEW_RECEIPTS_ONLY' if all(c['status'] == 'RECORDED' and c['analysis']['target_status'] != 'UNMET'
                                                       for c in report['cohorts']) else 'UNMET')
        report['qualification'] = 'Separate bounded native presentation/behavior, final integrity, cancellation and increasing-extent memory evidence still required. A latency miss requires the issue-authorized explicit disposition; no hard-gate waiver.'
    except BaseException:
        report['status'] = 'UNMET'; save(a.out/'report.json', report); raise
    save(a.out/'report.json', report)


if __name__ == '__main__': main()
