import pathlib
import re
import runpy
import sys

repo = pathlib.Path(sys.argv[1]).resolve()
root = pathlib.Path(__file__).resolve().parent
readme = (repo / 'js/bench/README.md').read_text()
for name, code in re.findall(r'^\x60{3}\w+ file=([\w./-]+)\n(.*?)^\x60{3}$', readme, re.M | re.S):
    if name not in {'setup.py', 'probe-tail.rs'}:
        continue
    (root / name).write_text(code)
(root / 'probe/src').mkdir(parents=True, exist_ok=True)
(root / 'input').mkdir(exist_ok=True)
original = sys.argv[:]
sys.argv = ['setup.py', str(repo), str(root)]
runpy.run_path(str(root / 'setup.py'))
sys.argv = original

entries = root / 'packages/entries'
entries.mkdir(exist_ok=True)
def put(name, src):
    (entries / (name + '.ts')).write_text(src.strip() + '\n')

put('count', f'export {{ countLetters as main }} from {str(repo / "apps/web-fixture/data/app.ts")!r};')
put('bell', f'''
import {{answer}} from {str(repo / "contract/cli/tests/bell/app/app.ts")!r};
export async function main(tag: string) {{
  calls = 0;
  const result = await answer("quiet", [tag]);
  if (calls !== 1 || !result.done) throw Error("recorded silence mismatch");
  return 1;
}}
let calls = 0;
export function silence(input: {{tag:string}}) {{
  if (input.tag !== "t1") throw Error("wrong recorded tag");
  calls++;
  return Promise.resolve(undefined);
}}''')
put('tide', f'''
import {{answer}} from {str(repo / "contract/cli/tests/tide/app/app.ts")!r};
let calls = 0;
async function recordedFetch(url: string) {{
  if (url !== "__PULL_ORIGIN__/pull?tag=t1") throw Error("wrong recorded URL");
  calls++;
  return {{ text: () => Promise.resolve("7") }};
}}
export async function main(tag: string) {{
  calls = 0;
  const result = await answer("pull", [tag]);
  if (calls !== 1) throw Error("recorded fetch count mismatch");
  return result.n;
}}
export {{recordedFetch}};''')
put('station', '''
type Station = {name:string,minute:number,north:boolean};
function departures(rows:Station[]) {
  const upcoming=rows.filter(s=>s.north && s.minute>=600).sort((a,b)=>a.minute-b.minute);
  return {first:upcoming[0].name,departures:upcoming.map(s=>s.minute)};
}
export function main(text:string) {return JSON.stringify(departures(JSON.parse(text)));}''')
put('zod', '''
import {z} from "zod";
z.config({jitless:true});
const schema = z.object({n:z.number()});
export function main(text:string) {return schema.parse({n:Number(text)}).n;}''')
put('effect', '''
import {Effect} from "effect";
export function main(text:string) {return Effect.runSync(Effect.map(Effect.succeed(Number(text)), n=>n+1));}''')
put('marked', '''
import {marked} from "marked";
export function main(text:string) {return marked.parse(text,{async:false});}''')
