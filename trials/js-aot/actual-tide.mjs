import { readFileSync, writeFileSync } from 'node:fs';
let calls=0;
const server=Bun.serve({
  hostname:'127.0.0.1',port:0,
  fetch(request){
    if (new URL(request.url).pathname!== '/pull' || new URL(request.url).searchParams.get('tag')!=='t1')
      throw Error('unexpected URL');
    calls++;
    return new Response('7');
  }
});
try {
  const source=readFileSync(process.argv[2],'utf8');
  if (source.split('__PULL_ORIGIN__').length!==2) throw Error('one origin declaration');
  writeFileSync('input/tide-real.ts',source.replace('__PULL_ORIGIN__',server.url.origin));
  const mod=await import('./input/tide-real.ts');
  const result=await mod.answer('pull',['t1']);
  if (result.n!==7 || calls!==1) throw Error('wrong answer or fetch count');
  console.log('Tide production fetch: checked 7 and one loopback request');
} finally { server.stop(); }
