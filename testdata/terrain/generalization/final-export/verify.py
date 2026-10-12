#!/usr/bin/env python3
"""Portable invocation adapter; the original numerical oracle is unchanged."""
import argparse
import copy
import hashlib
import importlib.util
import json
from pathlib import Path

if not __debug__:
    raise RuntimeError('Run without -O/PYTHONOPTIMIZE: assertions are acceptance checks')

ROOT = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('frozen_oracle', ROOT/'frozen_oracle.py')
oracle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oracle)
FROZEN_PLAN = copy.deepcopy(oracle.PLAN)
REFERENCE = json.loads((ROOT/'source-document.json').read_text())
FROZEN_HASH = '99cefbc5db37788a857b5a1592fc7cbd3e80cf5e09ad592140d72e0cb8df41b4'
assert oracle.sha(ROOT/'frozen_oracle.py') == FROZEN_HASH, 'original numerical oracle changed'
assert oracle.sha(ROOT/'plan.json') == 'bd69940c33333bd78cf2123ba2fe49726718ee1f65b5aa4ed101c675de6c778d', 'predeclared bound changed'


def normalize_pipeline(pipeline):
    mapping = {node['id']: f'node-{i}' for i, node in enumerate(pipeline['nodes'])}
    assert len(mapping) == len(pipeline['nodes']), 'duplicate node IDs'
    def visit(value):
        if isinstance(value, str): return mapping.get(value, value)
        if isinstance(value, list): return [visit(v) for v in value]
        if isinstance(value, dict): return {k:visit(v) for k,v in value.items()}
        return value
    return visit(pipeline)


def check_project(package, layer_id=None):
    project = json.loads((package/'project.json').read_text())
    assert project['crs'] == FROZEN_PLAN['grid']['crs'], 'map and processing CRS must match'
    def layers(items):
        for layer in items:
            yield layer
            if isinstance(layer.get('children'), list): yield from layers(layer['children'])
    candidates = [l for l in layers(project['layers']) if isinstance(l.get('document'), dict)
                  and (layer_id is None or l['id'] == layer_id)]
    assert len(candidates) == 1, 'select one terrain layer with --layer'
    layer = candidates[0]; d = layer['document']
    assert any(l['id']==layer['id'] for l in project['layers']), 'this fixture runner requires a root terrain layer'
    assert d['processing'] == REFERENCE['processing'], 'fixed grid/selection changed'
    assert d['preprocessing'] == REFERENCE['preprocessing'], 'resampling/void-fill changed'
    assert d['map_scale_denominator'] == FROZEN_PLAN['source_scale'], 'input must store 500000; execution uses typed scale edits'
    assert normalize_pipeline(d['pipeline']) == normalize_pipeline(REFERENCE['pipeline']), 'Swiss v1 graph/parameters/edges changed'
    assert len(d['sources']) == 1 and not d.get('legacy') and not d.get('legacy_notes'), 'unexpected source/legacy data'
    assert not d.get('retouch'), 'retouch is outside this fixed oracle'
    source, expected = d['sources'][0], REFERENCE['sources'][0]
    for field in ['horizontal_crs','geo_transform','size','band']:
        assert source[field] == expected[field], f'source {field} changed'
    assert source['location']['type'] == 'managed', 'recreation must use managed_copy'
    descriptor = source['location']['file']
    assert descriptor['sha256'] == expected['location']['file']['sha256'], 'wrong DEM window'
    assert descriptor['bytes'] == expected['location']['file']['bytes'], 'wrong DEM length'
    assert source['revision'] == expected['revision'], 'source revision changed'
    operation = source['preparation']['horizontal_operation']
    old = expected['preparation']['horizontal_operation']
    for field in ['pipeline','source_crs','processing_crs','area_of_interest_wgs84','source_epoch','processing_epoch','grids']:
        assert operation[field] == old[field], f'pinned projection {field} changed; qualify a new fixture explicitly'
    # Project/source/node UUIDs, package timestamps, provenance labels and current
    # PROJ version/database receipt may differ after typed reconstruction. Record
    # those differences, but never relax numeric source/grid/pipeline contracts.
    assert descriptor in d['managed_files'], 'source asset missing from managed inventory'
    assert source['preparation']['dependency_manifest'] in d['managed_files'], 'preparation manifest missing from inventory'
    for file in d['managed_files']:
        path=(package/file['path']).resolve()
        assert path.is_relative_to(package.resolve()), 'asset path escapes package'
        assert path.stat().st_size == file['bytes'] and oracle.sha(path)==file['sha256'], 'managed asset integrity failure'
    return layer['id'], d


def configure(package, layer, cli=None, cli_sha=None, cli_commit=None):
    layer,d = check_project(package,layer)
    plan=copy.deepcopy(FROZEN_PLAN)
    plan.update(source_package=str(package),layer=layer,source_inventory=oracle.inventory(package),
                node_operations=[n['operation'] for n in d['pipeline']['nodes']])
    if cli is not None:
        assert cli_sha is not None and oracle.sha(cli)==cli_sha.lower(), '--cli-sha256 does not match selected binary'
        assert cli_commit and len(cli_commit)==40 and all(c in '0123456789abcdef' for c in cli_commit.lower()), '--cli-commit must name the verified source commit'
        plan.update(cli=str(cli),cli_sha256=cli_sha.lower(),cli_source=cli_commit.lower())
    oracle.PLAN=plan
    oracle.check_plan()
    return d


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    mode=parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--check-project',type=Path)
    mode.add_argument('--execute',type=Path,help='new run directory; invokes actual CLI exports')
    mode.add_argument('--analyze',type=Path,help='analysis only; no CLI invocation')
    mode.add_argument('--self-test',action='store_true')
    parser.add_argument('--project',type=Path)
    parser.add_argument('--layer')
    parser.add_argument('--cli',type=Path)
    parser.add_argument('--cli-sha256')
    parser.add_argument('--cli-commit',help='source commit from independently verified build provenance')
    parser.add_argument('--assessment-pair',action='store_true')
    args=parser.parse_args()
    if args.self_test:
        oracle.self_test(); return
    if args.check_project:
        configure(args.check_project.resolve(),args.layer)
        print('PASS exact DEM/grid/preprocessing/Swiss graph and all managed bytes; UUIDs normalized only'); return
    if args.execute:
        if args.project is None or args.cli is None or args.cli_sha256 is None or args.cli_commit is None:
            parser.error('--execute requires --project --cli --cli-sha256 --cli-commit')
        d=configure(args.project.resolve(),args.layer,args.cli.resolve(),args.cli_sha256,args.cli_commit)
        oracle.execute(args.execute.resolve(),args.assessment_pair)
        oracle.save(args.execute/'portable-invocation.json', {'adapter_sha256':oracle.sha(Path(__file__)),
            'frozen_oracle_sha256':FROZEN_HASH,'projection_receipt':d['sources'][0]['preparation']['horizontal_operation'],
            'scope':'Same frozen numerical oracle; input UUID/package metadata differences admitted only after exact semantic/hash checks.'})
        return
    run=args.analyze.resolve(); plan=json.loads((run/'plan.json').read_text())
    # Only invocation/identity fields may vary; every numeric bound and physical
    # lattice must remain precisely the frozen predeclaration.
    for key,value in FROZEN_PLAN.items():
        if key not in {'source_package','layer','source_inventory','node_operations','cli','cli_sha256','cli_source'}:
            assert plan[key]==value, f'analysis plan changed: {key}'
    oracle.PLAN=plan
    oracle.analyze(run)


if __name__=='__main__': main()
