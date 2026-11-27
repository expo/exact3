import json
import os
import pathlib
import random
import subprocess
import sys
import tempfile
import time
from subjects import subjects

exact = sys.argv[1]
results = pathlib.Path(sys.argv[2])
samples = int(sys.argv[3]) if len(sys.argv)>3 else 11
selector = sys.argv[4] if len(sys.argv)>4 else 'base'
cpu, = os.sched_getaffinity(0)
build = json.loads(pathlib.Path('build-results.json').read_text())
jobs = {}
def add(engine, job, variant, kind, suffix, build_result=False, executable=None, override=None):
    path = f'input/{job}.{suffix}'
    if build_result and build[path]['rc']:
        return
    if executable is None:
        executable = {'exact':exact,'quick':'./aot-quick','hermes':'./aot-hermes'}[engine]
    if not pathlib.Path(executable).is_file():
        return
    args = override or subjects[job]
    warm = job.startswith(('j1','j3','j7'))
    jobs[engine,job,variant] = (path, [executable,kind,path,job,*args, 'warm' if warm else '-'])

for job in subjects:
    if selector=='effect' and job!='effect':
        continue
    if selector=='embed':
        if job=='j8':
            for engine,ext in [('quick','quick'),('hermes','hbc')]:
                for variant in ['lean','embedded']:
                    add(engine,job,variant,'bytecode',f'bundle.{ext}',executable=f'./aot-{engine}-{variant}')
            add('exact',job,'embedded-bytecode','bytecode','bundle.exact',executable=exact+'-embedded')
            add('exact',job,'embedded-snapshot','snapshot','bundle.snapshot',executable=exact+'-embedded')
            add('exact',job,'fold-source','source','fold.mjs')
            add('exact',job,'fold-bytecode','bytecode','fold.exact')
        if job=='j7':
            add('exact',job,'fill-floor','bytecode','floor.exact',override=('-', 'number', '7'))
        continue
    if selector=='native':
        for variant in ('typed','untyped','typed-any'):
            add('hermes',job,variant,'native','source.js',executable=f'./typed/{job}.{variant}.bin')
        continue
    if selector=='extra':
        for engine in ('quick','hermes'):
            for variant in ['defer','fold']:
                for suffix,kind in [('js','source'),('quick' if engine=='quick' else 'hbc','bytecode')]:
                    if (job=='j8' or variant=='defer') and pathlib.Path(f'input/{job}.{variant}.{suffix}').is_file():
                        add(engine,job,f'{variant}-{kind}',kind,f'{variant}.{suffix}')
        continue
    add('exact',job,'source','source','source.mjs')
    add('exact',job,'bundle','source','bundle.mjs')
    add('quick',job,'source','source','source.js')
    add('quick',job,'bundle','source','bundle.js')
    add('hermes',job,'source','source','source.js')
    add('hermes',job,'bundle','source','bundle.js')
    add('hermes',job,'lazy-source','lazy','source.js')
    add('hermes',job,'lazy-bundle','lazy','bundle.js')
    for variant in ['source','bundle']:
        add('exact',job,variant+'-bytecode','bytecode',variant+'.exact',True)
        add('exact',job,variant+'-snapshot','snapshot',variant+'.snapshot','input/'+job+'.'+variant+'.snapshot' in build)
        if ('exact',job,variant+'-snapshot') in jobs and not pathlib.Path(f'input/{job}.{variant}.snapshot').is_file():
            del jobs['exact',job,variant+'-snapshot']
        add('quick',job,variant+'-bytecode','bytecode',variant+'.quick',True)
        add('hermes',job,variant+'-bytecode','bytecode',variant+'.hbc',True)
    add('hermes',job,'lazy-hbc','bytecode','bundle.lazy.hbc',True)

with results.open('w') as out:
    rejected=set()
    rng=random.Random(1189)
    for rep in range(samples):
        order=list(jobs)
        rng.shuffle(order)
        for key in order:
            if key in rejected: continue
            path, cmd = jobs[key]
            started=time.perf_counter_ns()
            with tempfile.TemporaryFile(mode='w+t') as err:
                p=subprocess.Popen(cmd,stdout=subprocess.PIPE,stderr=err,text=True)
                first=p.stdout.readline()
                process_ms=(time.perf_counter_ns()-started)/1e6
                remaining=p.stdout.read()
                p.wait()
                err.seek(0)
                error=err.read()
            row=dict(zip(('engine','job','variant'),key),rep=rep,cpu=cpu,rc=p.returncode)
            if p.returncode:
                row['refusal']=error[:3000]
                rejected.add(key)
                print('refused',key,error.splitlines()[:4],flush=True)
            else:
                row['process_ms']=process_ms
                native_suffix = {'typed':'o', 'untyped':'untyped.o', 'typed-any':'any.o'}
                module = pathlib.Path(f'typed/{key[1]}.{native_suffix[key[2]]}') if selector=='native' else pathlib.Path(path)
                row['bytes'] = module.stat().st_size
                row['elf_bytes'] = pathlib.Path(cmd[0]).stat().st_size
                row['timing']={}
                for line in (first+remaining).splitlines():
                    name,elapsed,open_ms,load,rss=line.split(',')
                    row['timing'][name]=[float(elapsed),float(open_ms),float(load),int(rss)]
                assert 'launch' in row['timing'] and (cmd[-1]!='warm' or 'warm' in row['timing']), row
            out.write(json.dumps(row)+'\n')
            out.flush()
        print(f'{rep+1}/{samples} readings x {len(jobs)-len(rejected)} successful groups',flush=True)
