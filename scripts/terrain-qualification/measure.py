#!/usr/bin/env python3
"""Run the ordinary shared export adapter; sample RSS separately. Explicit execution only.
Does not launch GUI, build code, clear caches, download fixtures or qualify native previews.
"""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import time
from prepare import sha, save, inventory, require_quiet_receipt
from report import summary

HERE=Path(__file__).resolve().parent
MAX_SECONDS=1800
MAX_RSS_SAMPLES=18000

def sample_phase(path):
    try: return path.read_text()
    except FileNotFoundError: return 'unknown'

def record_rss_sample(current, before, after, highest, baseline_peaks):
    # A phase transition during ps cannot identify the sample's baseline.
    # Keep its RSS in the total peak and raw receipt, without inventing a
    # loaded/prepared/settled attribution from only the later phase.
    phase=before if before==after else 'transition'
    if current is not None:
        highest=max(highest,current)
        if phase in ('process_baseline','loaded_baseline','prepared_baseline','settled_baseline'):
            baseline_peaks[phase]=max(baseline_peaks.get(phase,0),current)
    return highest,phase

def metadata(argv):
    r=subprocess.run(argv,capture_output=True,text=True,timeout=30)
    if len(r.stdout)+len(r.stderr)>2*1024*1024: raise ValueError('metadata output exceeds 2MiB')
    return {'argv':argv,'exit':r.returncode,'stdout':r.stdout,'stderr':r.stderr}

def measure(helper, package, out, memory_cap, *, mode='export', expected_dimensions=(1181,1181), attempt_count=11):
    if mode not in ('export','memory-export','preview') or attempt_count not in (1,11):
        raise ValueError('unknown fixed measurement mode')
    out.mkdir()
    work=out/'job';work.mkdir()
    stdout=out/'stdout';stderr=out/'stderr';timefile=out/'time.txt'
    argv=['/usr/bin/time','-l','-o',str(timefile),str(helper),mode,str(package),str(work)]
    started=time.monotonic();samples=0;highest=0;helper_pid=None;timeout=False;baseline_peaks={}
    with stdout.open('wb') as so,stderr.open('wb') as se,(out/'rss.jsonl').open('w') as rss:
        proc=subprocess.Popen(argv,stdout=so,stderr=se,start_new_session=True)
        try:
            while proc.poll() is None:
                if (time.monotonic()-started>MAX_SECONDS or samples>=MAX_RSS_SAMPLES
                    or stdout.stat().st_size+stderr.stat().st_size>8*1024*1024):
                    timeout=True;os.killpg(proc.pid,signal.SIGTERM)
                    try:proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:os.killpg(proc.pid,signal.SIGKILL);proc.wait()
                    break
                if helper_pid is None and (work/'pid').exists():
                    text=(work/'pid').read_text()
                    if text.strip().isdigit():helper_pid=int(text)
                if helper_pid is not None:
                    before=sample_phase(work/'phase')
                    result=subprocess.run(['/bin/ps','-o','rss=','-p',str(helper_pid)],capture_output=True,text=True,timeout=2)
                    after=sample_phase(work/'phase')
                    try: current=int(result.stdout.strip())*1024
                    except ValueError: current=None
                    highest,phase=record_rss_sample(current,before,after,highest,baseline_peaks)
                    rss.write(json.dumps({'elapsed_seconds':time.monotonic()-started,'pid':helper_pid,'rss_bytes':current,
                                          'phase':phase,'phase_before':before,'phase_after':after})+'\n')
                    samples+=1
                time.sleep(.1)
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid,signal.SIGTERM)
                try:proc.wait(timeout=5)
                except subprocess.TimeoutExpired:os.killpg(proc.pid,signal.SIGKILL);proc.wait()
    raw_time=timefile.read_text() if timefile.exists() else ''
    peaks=re.findall(r'^\s*(\d+)\s+maximum resident set size\s*$',raw_time,re.M)
    # Darwin /usr/bin/time -l reports this rusage field in bytes. Linux is
    # refused up front; sampled ps RSS is KiB and explicitly converted above.
    maximum_rss=int(peaks[0]) if len(peaks)==1 else None
    receipt=work/'attempts.jsonl'
    if receipt.exists() and receipt.stat().st_size>1024*1024:raise ValueError('export receipt exceeds 1MiB')
    records=[json.loads(line) for line in receipt.read_text().splitlines()] if receipt.exists() else []
    if mode=='preview':
        # `package` is the small frozen preview spec here. The same bounded
        # process/RSS lifecycle is reused; preview.py validates canvas receipts,
        # never treating them as export or native presentation events.
        return {'argv':argv,'exit':proc.returncode,'timeout':timeout,'helper_pid':helper_pid,
                'rss_samples':samples,'ps_sampled_peak_bytes':highest,
                'baseline_sampled_peaks_bytes':baseline_peaks,
                'time_maximum_rss_bytes':maximum_rss,'all_records':records,
                'diagnostic_logs_exceeded':stdout.stat().st_size+stderr.stat().st_size>8*1024*1024,
                'outputs':inventory(work)}
    attempts=[r for r in records if r.get('event')=='export']
    unmet=[]
    if proc.returncode or timeout:unmet.append('process_failure_or_timeout')
    if [r['index'] for r in attempts]!=list(range(attempt_count)):unmet.append('missing_or_duplicate_attempt')
    if maximum_rss is None:unmet.append('missing_process_peak_rss')
    for r in attempts:
        t=r.get('timings') or {}
        reasons=[]
        if r.get('state')!='committed':reasons.append('not_committed')
        if (r.get('width'),r.get('height'))!=tuple(expected_dimensions):reasons.append('wrong_dimensions')
        if t.get('committed_runs')!=1 or t.get('run_attempts')!=1:reasons.append('not_one_export_job')
        if t.get('cpu_nodes',0)+t.get('metal_nodes',0)<=0:reasons.append('no_numeric_execution')
        if t.get('saturated'):reasons.append('counter_overflow')
        if t.get('ledger_high_water_bytes',0)>t.get('ledger_limit_bytes',0):reasons.append('ledger_limit_exceeded')
        if not t.get('ledger_limit_bytes'):reasons.append('missing_ledger')
        elif t['ledger_limit_bytes']>memory_cap:reasons.append('policy_memory_cap_exceeded')
        r['unmet']=reasons
        unmet.extend(f"attempt_{r['index']}:{reason}" for reason in reasons)
    warm=[r['elapsed_seconds'] for r in attempts if r['index']>0]
    return {'status':'RECORDED' if not unmet else 'UNMET','argv':argv,'exit':proc.returncode,
            'timeout':timeout,'helper_pid':helper_pid,'rss_samples':samples,'ps_sampled_peak_bytes':highest,
            'baseline_sampled_peaks_bytes':baseline_peaks,'policy_memory_cap_bytes':memory_cap,
            'time_maximum_rss_bytes':maximum_rss,'all_records':records,'warm_inclusive':summary(warm),
            'unmet':unmet,'outputs':inventory(work),'limitations':
            ('Export timings, not a native preview qualification. Shared ledger high-water is process cumulative. ps sampled maximum is a lower bound; time -l is separate absolute process peak. Fresh immutable job/executor each iteration, one process/Engine for all eleven. No outlier deletion.' if mode=='export' else
             'One ordinary immutable Final export per fresh process. Adapter elapsed includes explicit baseline holds. Shared ledger and absolute process RSS are separate; sampled RSS is a lower bound, not GPU-driver total residency. No latency or memory-trend acceptance inferred.')}

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--preparation',type=Path,required=True)
    p.add_argument('--helper',type=Path,required=True);p.add_argument('--helper-sha256',required=True)
    p.add_argument('--artifact-receipt',type=Path,required=True)
    p.add_argument('--quiet-receipt',type=Path,required=True,help='Operator record of no simultaneous builds/renders, power/thermal and cache controls')
    p.add_argument('--out',type=Path,required=True);p.add_argument('--execute',action='store_true')
    a=p.parse_args()
    if not a.execute:raise SystemExit('No measurement executed; --execute requires an authorized exclusive slot.')
    if platform.system()!='Darwin':raise ValueError('this runner records macOS time/ps semantics only')
    quiet=require_quiet_receipt(json.loads(a.quiet_receipt.read_text()))
    if sha(a.helper)!=a.helper_sha256:raise ValueError('helper hash mismatch')
    artifact=json.loads(a.artifact_receipt.read_text())
    if artifact.get('swift_profile')!='Release' or artifact.get('rust_profile')!='Release':raise ValueError('both exact Swift/Rust Release profiles required')
    prepared=json.loads(a.preparation.read_text())
    if prepared.get('status')!='PREPARED_NOT_QUALIFIED' or len(prepared['maps'])!=4:raise ValueError('four prepared maps required')
    if prepared['helper_sha256']!=sha(a.helper):raise ValueError('setup and measurement helper differ')
    if prepared['spec_sha256']!=sha(HERE/'workloads/manifest.json'):raise ValueError('prepared workload definition changed')
    for m in prepared['maps']:
        if inventory(Path(m['package']))!=m['inventory']:raise ValueError('prepared package changed')
    a.out.mkdir(parents=True,exist_ok=False)
    report={'status':'RUNNING','artifact':artifact,'artifact_receipt_sha256':sha(a.artifact_receipt),
            'quiet_receipt':quiet,'quiet_receipt_sha256':sha(a.quiet_receipt),'preparation_sha256':sha(a.preparation),
            'runner_sha256':sha(__file__),'helper_sha256':sha(a.helper),'cohorts':[]}
    commands=[['/usr/bin/sw_vers'],['/usr/sbin/sysctl','hw.model','hw.memsize','machdep.cpu.brand_string'],
              ['/usr/sbin/system_profiler','SPHardwareDataType','SPDisplaysDataType','-json'],
              ['/usr/bin/pmset','-g','batt'],['/usr/bin/pmset','-g','therm'],['/bin/ps','-axo','pid,pcpu,comm']]
    report['before']=[metadata(c) for c in commands]
    ram=metadata(['/usr/sbin/sysctl','-n','hw.memsize']);report['physical_ram_receipt']=ram
    physical_ram=int(ram['stdout'].strip())
    if ram['exit'] or physical_ram<=0:raise ValueError('cannot identify physical RAM')
    memory_cap=min(2*1024**3,physical_ram//4)
    save(a.out/'report.json',report)
    try:
        for m in prepared['maps']:
            result=measure(a.helper.resolve(),Path(m['package']),a.out/m['id'],memory_cap)
            result['workload']=m['id'];report['cohorts'].append(result)
            if inventory(Path(m['package']))!=m['inventory']:result['unmet'].append('source_package_mutated');result['status']='UNMET'
            save(a.out/'report.json',report)
        report['after']=[metadata(c) for c in commands[-3:]]
        report['status']='EXPORT_RECEIPTS_ONLY' if all(c['status']=='RECORDED' for c in report['cohorts']) else 'UNMET'
        report['qualification']='PENDING: shared-canvas 512/2048 GPU-completion measurements, separate native presentation, increasing extents, cancellation, resilience/offline and remaining issue gates'
    except BaseException:
        report['status']='FAILED';save(a.out/'report.json',report);raise
    save(a.out/'report.json',report)

if __name__=='__main__':main()
