import json
import pathlib
import subprocess
import sys
from subjects import subjects

exact = sys.argv[1]
hc = 'hermes-build/bin/hermesc'
records = {}
def run(label, cmd):
    p = subprocess.run(cmd, capture_output=True, text=True)
    records[label] = {'rc': p.returncode, 'output': (p.stdout + p.stderr)[:4500]}
    pathlib.Path('build-results.json').write_text(json.dumps(records, indent=2) + '\n')
    if p.returncode:
        print(label, 'refused', (p.stderr or p.stdout).splitlines()[:3], flush=True)
    return not p.returncode

for job in subjects:
    for variant in ('source','bundle'):
        path = f'input/{job}.{variant}'
        if run(path+'.exact', [exact,'build',path+'.mjs',path+'.exact']):
            run(path+'.snapshot',[exact,'freeze',path+'.exact',path+'.snapshot'])
        run(path+'.quick',['./aot-quick','build',path+'.js',path+'.quick'])
        run(path+'.hbc',[hc,'-O','-emit-binary','-out',path+'.hbc',path+'.js'])
        if variant=='bundle':
            run(path+'.lazy.hbc',[hc,'-O','-lazy','-emit-binary','-out',path+'.lazy.hbc',path+'.js'])
            run(path+'.eager.hbc',[hc,'-O','-eager','-emit-binary','-out',path+'.eager.hbc',path+'.js'])
    for variant in ('defer', 'fold'):
        path = f'input/{job}.{variant}'
        if pathlib.Path(path + '.js').is_file():
            run(path+'.hbc',[hc,'-O','-emit-binary','-out',path+'.hbc',path+'.js'])
            run(path+'.quick',['./aot-quick','build',path+'.js',path+'.quick'])
    for variant in ('fold', 'floor'):
        path = f'input/{job}.{variant}'
        if pathlib.Path(path + '.mjs').is_file():
            run(path+'.exact',[exact,'build',path+'.mjs',path+'.exact'])
