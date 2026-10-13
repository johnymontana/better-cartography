#!/usr/bin/env python3
"""Read-only RSS sampler for an already running QA app PID. Never launches/stops it.
The sampled maximum is a lower bound; pair with an OS high-water receipt for total peak.
"""
import argparse
import json
from pathlib import Path
import subprocess
import time
from measure import record_rss_sample

def phase_name(path):
    try:
        with path.open('rb') as stream: raw=stream.read(129)
    except FileNotFoundError: return 'unspecified'
    if len(raw)>128: raise ValueError('phase record exceeds128 bytes')
    return raw.decode('utf-8').strip()

def sample(pid, identity, phase_file):
    before=phase_name(phase_file)
    r=subprocess.run(['/bin/ps','-o','rss=,lstart=','-p',str(pid)],capture_output=True,text=True,timeout=2)
    after=phase_name(phase_file)
    fields=r.stdout.strip().split(maxsplit=1)
    if len(fields)!=2 or fields[1]!=identity: return None
    rss=int(fields[0])*1024
    _,phase=record_rss_sample(rss,before,after,0,{})
    return {'rss_bytes':rss,'phase':phase,'phase_before':before,'phase_after':after}

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--pid',type=int,required=True);p.add_argument('--out',type=Path,required=True)
    p.add_argument('--phase-file',type=Path,required=True,help='Operator-maintained stage name, max128 bytes')
    p.add_argument('--stop-file',type=Path,required=True,help='Fresh sentinel path; creation ends sampling only')
    p.add_argument('--seconds',type=int,default=900);p.add_argument('--execute',action='store_true')
    a=p.parse_args()
    if not a.execute:raise SystemExit('Not executed. Use only in the authorized measurement window.')
    if not 0<a.pid or not 1<=a.seconds<=1800:raise ValueError('invalid PID or duration')
    if a.stop_file.exists():raise ValueError('stop sentinel already exists')
    start=time.monotonic();peak=0;count=0;reason='duration_cap'
    with a.out.open('x') as out:
        # The lstart field identifies this incarnation; PID reuse ends the run.
        identity=subprocess.check_output(['/bin/ps','-o','lstart=','-p',str(a.pid)],text=True).strip()
        if not identity:raise ValueError('PID not alive')
        out.write(json.dumps({'event':'begin','pid':a.pid,'process_start':identity,'duration_cap_seconds':a.seconds})+'\n')
        while time.monotonic()-start<a.seconds and count<18000:
            if a.stop_file.exists():reason='stop_sentinel';break
            current=sample(a.pid,identity,a.phase_file)
            if current is None:reason='process_ended_or_replaced';break
            peak=max(peak,current['rss_bytes'])
            out.write(json.dumps({'event':'sample','elapsed_seconds':time.monotonic()-start,**current})+'\n')
            out.flush();count+=1;time.sleep(.1)
        out.write(json.dumps({'event':'end','reason':reason,'count':count,'sampled_peak_rss_bytes':peak,
            'qualification':'SAMPLED LOWER BOUND ONLY; no native/driver high-water or cancellation-latency claim'})+'\n')

if __name__=='__main__':main()
