import { rolldown } from 'rolldown';
import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

const [repo, root] = process.argv.slice(2);
const entry = name => resolve(root, 'packages/entries', name + '.ts');
const out = (name, variant, format) => resolve(root, 'input', name + '.' + variant + '.' + format);
const exportsMain = code => {
  const pattern = /\bexport (?=function main\()/g;
  if ([...code.matchAll(pattern)].length !== 1) throw Error('one direct export required');
  return '"use strict";\n' + code.replace(pattern, '') + '\nglobalThis.main=main;\n';
};

for (const name of ['count','bell','tide','station','zod','effect','marked','j1-1','j1-2','j1-4','j3','j7','j8']) {
  const bench = name.startsWith('j');
  const file = bench ? resolve(root, 'input', name + '.mjs') : entry(name);
  if (bench) {
    const raw = readFileSync(file, 'utf8');
    writeFileSync(out(name, 'source','mjs'), raw);
    writeFileSync(out(name, 'source','js'), exportsMain(raw));
  }
  if (name === 'count') {
    const raw = Bun.file(resolve(repo, 'apps/web-fixture/data/app.ts'));
    const stripped = new Bun.Transpiler({loader:'ts'}).transformSync(await raw.text())
      .replace('function countLetters(', 'function main(');
    writeFileSync(out(name, 'source','mjs'), stripped);
    writeFileSync(out(name, 'source','js'), exportsMain(stripped));
  }
  for (const variant of bench || name === 'count' ? ['bundle'] : ['source','bundle']) {
    const plugins = [];
    if (name === 'bell') plugins.push({
      name:'recorded-silence',
      resolveId(id) { if (id === '@fixture/bell') return 'recorded-silence'; },
      load(id) { if (id === 'recorded-silence') return `export {silence} from ${JSON.stringify(file)};`; }
    });
    if (name === 'tide') plugins.push({
      name:'recorded-fetch',
      transform(code,id) {
        if (!id.endsWith('/tide/app/app.ts')) return;
        const anchor = 'await fetch(';
        if (code.split(anchor).length !== 2) throw Error('one recorded fetch call required');
        return `import {recordedFetch} from ${JSON.stringify(file)};\n` + code.replace(anchor,'await recordedFetch(');
      }
    });
    const build = await rolldown({ input:file, platform:'browser', treeshake:variant==='bundle', plugins });
    for (const [format,suffix] of [['esm','mjs'],['iife','js']]) {
      const {output} = await build.generate({ format, name:'Bench', minify:variant==='bundle', codeSplitting:false });
      if (output.length !== 1 || output[0].type !== 'chunk') throw Error('one chunk required');
      const bind = suffix==='js' ? '\nglobalThis.main=Bench.main;\n' : '';
      writeFileSync(out(name,variant,suffix), output[0].code + bind);
      if (variant==='bundle' && suffix==='js' && !bench) {
        const closure = 'function loadForFirstCall(){\n' + output[0].code + '\nreturn Bench.main;}';
        const body = '"use strict";\n' + closure
          + '\nlet entry;globalThis.main=function(input){return (entry??=loadForFirstCall())(input)};';
        writeFileSync(out(name,'defer','js'),body);
      }
    }
    await build.close();
  }
}
