#!/usr/bin/env python3
"""Measure fixed full-source exports with ordinary admission. Never infer a memory pass."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import platform

from measure import measure, metadata
from memory_prepare import case, SPEC
from prepare import sha, save, inventory

HERE = Path(__file__).resolve().parent


def worldfile(extent, width, height):
    x0,y0,x1,y1 = extent
    dx,dy = (x1-x0)/width,(y1-y0)/height
    return [dx,0.,0.,-dy,x0+dx/2,y1-dy/2]


def check_job(result, normal_limit):
    """Receipt sufficiency, not a fitted RSS/algorithm threshold or a trend pass."""
    reasons = []
    attempts = [row for row in result['all_records'] if row.get('event') == 'export']
    if len(attempts) != 1: return ['expected_one_extent_export']
    attempt = attempts[0]; timing = attempt.get('timings') or {}
    if attempt.get('state') != 'committed' or attempt.get('cancelled'):
        reasons.append('refusal_or_cancel_is_not_bounded_execution')
    if attempt.get('quality') != 'final': reasons.append('not_final')
    if timing.get('ledger_limit_bytes') != normal_limit: reasons.append('ordinary_process_budget_changed')
    for key in ('completed_warps','completed_strips'):
        if timing.get(key,0) <= 0: reasons.append('missing_'+key)
    if timing.get('cpu_nodes',0)+timing.get('metal_nodes',0) <= 0:
        reasons.append('no_numeric_execution')
    phases = {row.get('phase'):row for row in result['all_records'] if row.get('event')=='phase'}
    for name in ('process_baseline','loaded_baseline','prepared_baseline','rendering','settled_baseline'):
        if name not in phases: reasons.append('missing_phase_'+name)
    for name in ('loaded_baseline','prepared_baseline','settled_baseline'):
        t = phases.get(name,{}).get('timings') or {}
        if t.get('ledger_limit_bytes') != normal_limit or 'ledger_live_bytes' not in t or 'ledger_high_water_bytes' not in t:
            reasons.append('missing_phase_ledger_'+name)
        if not result['baseline_sampled_peaks_bytes'].get(name):
            reasons.append('missing_phase_rss_'+name)
    finished = [row for row in result['all_records'] if row.get('event')=='finished']
    if len(finished)!=1 or finished[0].get('attempts')!=1 or finished[0].get('failures')!=0:
        reasons.append('incomplete_terminal_receipt')
    return reasons


def check_output(directory, w, spec):
    from PIL import Image
    from osgeo import osr
    output = spec['output']; width,height = output['width'],output['height']
    png = directory/'sample-00.png'; pgw=png.with_suffix('.pgw'); prj=png.with_suffix('.prj')
    coefficients = [float(value) for value in pgw.read_text().splitlines()]
    expected = worldfile(w['display_extent'],width,height)
    if len(coefficients)!=6 or not all(math.isfinite(x) for x in coefficients):
        raise ValueError('world file must have six finite coefficients')
    if any(abs(a-b)>spec['worldfile_absolute_error_m'] for a,b in zip(coefficients,expected)):
        raise ValueError('world file does not contain the full declared source extent')
    srs = osr.SpatialReference(); srs.ImportFromWkt(prj.read_text())
    target = osr.SpatialReference(); target.ImportFromEPSG(2056)
    srs.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    target.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    if not srs.IsSame(target): raise ValueError('export CRS changed')
    with Image.open(png) as image:
        image.load()
        if image.format!='PNG' or image.size!=(width,height): raise ValueError('decoded dimensions differ')
        rgba=image.convert('RGBA'); alpha=rgba.getchannel('A'); bbox=alpha.getbbox()
        if bbox is None or rgba.getpixel((width//2,height//2))[3]==0:
            raise ValueError('no real terrain content at full-source centre')
        if rgba.getpixel((0,height//2))[3]!=0 or rgba.getpixel((width-1,height//2))[3]!=0:
            raise ValueError('declared transparent aspect margins missing')
        decoded=hashlib.sha256(rgba.tobytes()).hexdigest()
    return {'width':width,'height':height,'worldfile':coefficients,'expected_worldfile':expected,
            'extent':w['display_extent'],'crs':'EPSG:2056','alpha_bbox':bbox,'decoded_rgba_sha256':decoded,
            'artifacts':{p.name:{'bytes':p.stat().st_size,'sha256':sha(p)} for p in (png,pgw,prj)}}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('preparation','helper','artifact-receipt','quiet-receipt','out'):
        parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--helper-sha256',required=True)
    parser.add_argument('--execute',action='store_true')
    args=parser.parse_args()
    if not args.execute: raise SystemExit('No measurement executed; explicit quiet owner slot required.')
    if platform.system()!='Darwin': raise ValueError('requires macOS time -l / ps semantics')
    if sha(args.helper)!=args.helper_sha256: raise ValueError('accepted helper hash mismatch')
    spec=json.loads(SPEC.read_text()); prepared=json.loads(args.preparation.read_text())
    if prepared.get('status')!='PREPARED_NOT_QUALIFIED' or prepared['spec_sha256']!=sha(SPEC) or prepared['spec']!=spec:
        raise ValueError('fixed prepared memory specification differs')
    if prepared['helper_sha256']!=sha(args.helper): raise ValueError('preparation helper differs')
    if [m['case']['processing']['width'] for m in prepared['maps']]!=[512,2048,4096]:
        raise ValueError('three ordered increasing extents required')
    artifact=json.loads(args.artifact_receipt.read_text()); quiet=json.loads(args.quiet_receipt.read_text())
    if artifact.get('swift_profile')!='Release' or artifact.get('rust_profile')!='Release':
        raise ValueError('both accepted Release profiles required')
    if prepared['artifact_receipt_sha256']!=sha(args.artifact_receipt): raise ValueError('accepted artifact receipt changed')
    if quiet.get('no_background_builds_or_renders') is not True:
        raise ValueError('explicit no-background-build/render operator receipt required')
    for m in prepared['maps']:
        n=m['case']['processing']['width']
        if m['case']!=case(spec,n): raise ValueError('extent/grid/support setup changed')
        if inventory(Path(m['package']))!=m['inventory'] or sha(m['source']['path'])!=m['source']['sha256']:
            raise ValueError('prepared local source/package changed')
    args.out.mkdir(parents=True,exist_ok=False); args.out=args.out.resolve()
    report={'version':1,'status':'RUNNING','bounded_memory_gate':'PENDING','cohorts':[],
            'spec':spec,'spec_sha256':sha(SPEC),'preparation_sha256':sha(args.preparation),
            'artifact':artifact,'artifact_receipt_sha256':sha(args.artifact_receipt),
            'quiet_receipt':quiet,'quiet_receipt_sha256':sha(args.quiet_receipt),'helper_sha256':sha(args.helper),
            'runner_sha256':sha(__file__),'shared_sampler_sha256':sha(HERE/'measure.py')}
    commands=[['/usr/bin/sw_vers'],['/usr/sbin/sysctl','hw.model','hw.memsize','machdep.cpu.brand_string'],
              ['/usr/sbin/system_profiler','SPHardwareDataType','SPDisplaysDataType','-json'],
              ['/usr/bin/pmset','-g','batt'],['/usr/bin/pmset','-g','therm'],['/bin/ps','-axo','pid,pcpu,comm']]
    report['before']=[metadata(command) for command in commands]
    ram=metadata(['/usr/sbin/sysctl','-n','hw.memsize']); report['physical_ram_receipt']=ram
    physical_ram=int(ram['stdout'].strip())
    if ram['exit'] or physical_ram<=0: raise ValueError('unknown physical RAM')
    issue_cap=min(spec['issue_cap_bytes'],physical_ram//4)
    normal_limit=min(spec['ordinary_process_requested_bytes'],issue_cap)
    report['normal_limit_bytes']=normal_limit; report['issue_cap_bytes']=issue_cap
    save(args.out/'report.json',report)
    try:
        for m in prepared['maps']:
            directory=args.out/m['id']
            result=measure(args.helper.resolve(),Path(m['package']),directory,issue_cap,
                           mode='memory-export',expected_dimensions=(2048,1280),attempt_count=1)
            result['unmet'].extend(check_job(result,normal_limit))
            result['case']=m['case']; result['source']=m['source']
            result['managed_inventory']=m['inventory']
            # Decode/hash after the measured child exits; reducer memory is not
            # charged to that child's RSS or reported as rendering performance.
            try: result['decoded_output']=check_output(directory/'job',m['case'],spec)
            except Exception as error:
                result['unmet'].append('artifact_check_failed:'+str(error))
            if inventory(Path(m['package']))!=m['inventory'] or sha(m['source']['path'])!=m['source']['sha256']:
                result['unmet'].append('source_or_package_mutated')
            result['status']='RECORDED_NOT_QUALIFIED' if not result['unmet'] else 'UNMET'
            report['cohorts'].append(result); save(args.out/'report.json',report)
        report['after']=[metadata(command) for command in commands[-3:]]
        complete=all(c['status']=='RECORDED_NOT_QUALIFIED' for c in report['cohorts'])
        report['status']='SERIES_RECORDED' if complete else 'UNMET'
        report['bounded_memory_gate']='PENDING_ENGINEERING_INTERPRETATION' if complete else 'UNMET'
        report['trend']=[{'source_cells':c['case']['source_cells'],
                         'source_float32_bytes':4*c['case']['source_cells'],
                         'source_file_bytes':c['source']['bytes'],
                         'source_tiff_blocks':(c['case']['processing']['width']//256)**2,
                         'process_peak_rss_bytes':c['time_maximum_rss_bytes'],
                         'phase_sampled_peak_rss_bytes':c['baseline_sampled_peaks_bytes'],
                         'phase_ledgers':[r for r in c['all_records'] if r.get('event')=='phase'],
                         'completed_job':[r for r in c['all_records'] if r.get('event')=='export']}
                        for c in report['cohorts']]
        report['limits']=['No total-RSS ceiling or fitted trend threshold; inspect all three successful full-coverage jobs before accepting bounded working sets.',
            'Loaded/prepared baselines and TIFF blocks/file sizes expose metadata growth context, not an isolated native-metadata allocation measurement.',
            'One process per extent; no cross-process OS page-cache cold claim. Ordinary Auto may fall back to CPU; actual counters only.',
            'ps is a sampled lower bound; Darwin time -l is absolute process peak, not total GPU-driver residency.',
            'Only hardware in receipts is tested; 16-GiB hardware, cancellation, Final preview latency and human gates are separate.']
    except BaseException:
        report['status']='FAILED'; report['bounded_memory_gate']='UNMET'; save(args.out/'report.json',report); raise
    save(args.out/'report.json',report)


if __name__=='__main__': main()
