from pathlib import Path
import re
from subprocess import run
root=Path(__file__).resolve().parent
(root / 'typed').mkdir(exist_ok=True)
def replace(src, old, new):
    assert src.count(old)==1,old
    return src.replace(old,new)
for job in ['j1-1','j1-2','j1-4','j3','j7','count']:
    src=(root/'input'/f'{job}.source.js').read_text()
    if job=='j1-1':
        # Fields added on the cold constructor paths cannot be reached for n=1.
        # The 1-shape bytecode body is retained for the unchanged-workload control.
        src=replace(src,'class Vec3 {constructor(i){','class Vec3 {x:number; y:number; z:number; constructor(i:number){')
        src=replace(src,'if(i>=1)this.color=1;if(i>=2)this.opacity=1;if(i>=3)this.tag=1;', '')
        src=replace(src,'const rays=[];','const rays: Vec3[]=[];')
        src=replace(src,'function main(){let sum=0;', 'function main(): number {let sum:number=0;')
    elif job in ('j1-2','j1-4'):
        src=replace(src,'class Vec3 {constructor(i){','class Vec3 {x:number; y:number; z:number; constructor(i:number){')
        src=replace(src,'const rays=[];','const rays: Vec3[]=[];')
    elif job=='j3':
        src=replace(src,'function main(text)', 'function main(text:string):string')
    elif job=='j7':
        src=replace(src,'function main(){','function main():number{')
        src=replace(src,'let sum=0;', 'let sum:number=0;')
    elif job=='count':
        src=replace(src,'function main(text)', 'function main(text:string):number')
    (root/'typed'/f'{job}.ts').write_text(src)
    if job=='j7':
        (root/'typed/j7.view.ts').write_text(
            replace(src,'const a=new Uint8Array','const a:Uint8Array=new Uint8Array'))
    if job=='count':
        (root/'typed/count.any.ts').write_text(
            replace(src,'let total','const value:any = text;\n  let total')
            .replace('text.length','value.length').replace('text.charCodeAt','value.charCodeAt'))
