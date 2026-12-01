import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// Real browser readbacks of every native boundary, range and lifecycle fixture.
import assert from 'node:assert/strict';
import { mkdir, readdir, rm, writeFile, copyFile } from 'node:fs/promises';
import { resolve } from 'node:path';
const { chromium: choose } = await import('../../../tools/browser/launch.mjs');
import { cargoArtifact } from '../../scripts/artifact.mjs';
const dist=resolve('game/target/cluster-revision-page');
await mkdir(`${dist}/shared`,{recursive:true});
// The recordings are this run's alone: an earlier revision's, under other names, are not counted with them.
for(const p of await readdir(dist)) if(p.endsWith('.json')) await rm(`${dist}/${p}`);
const run=Bun.spawn(['cargo','test','--manifest-path','game/Cargo.toml','-p','exact-game-3d','--test','suite','--','cluster_revision::','cluster_slices::'],{stdout:'inherit',stderr:'inherit',env:{...process.env,CARGO_BUILD_JOBS:'4',CARGO_PROFILE_DEV_DEBUG:'0',CARGO_INCREMENTAL:'0',CLUSTER_REVISION_RECORD:dist}});
assert.equal(await run.exited,0);
for(const name of ['command-reader.mjs','reply-schema.mjs','page.mjs','ring.mjs']) await copyFile(`gpu/ring/${name}`,`${dist}/${name}`);
await copyFile('gpu/web/shared/replies.mjs',`${dist}/shared/replies.mjs`);
const ring=await cargoArtifact(['build','--release','--manifest-path','gpu/Cargo.toml','-p','exact-gpu-ring-fixture','--target','wasm32-unknown-unknown'],{name:'exact_gpu_ring_fixture',kind:'cdylib',extension:'wasm'},{env:{CARGO_TARGET_DIR:resolve('gpu/target/lit-ring'),CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS:'true'}});
await copyFile(ring,`${dist}/fixture.wasm`);
const cases=(await readdir(dist)).filter(p=>p.endsWith('.json')).sort();
assert.equal(cases.length,9);
await writeFile(`${dist}/index.html`,'<!doctype html><canvas width="33" height="33"></canvas>');
await writeFile(`${dist}/check.mjs`, `import {make,decodeReplies} from './page.mjs';
const hex=s=>Uint8Array.from(s.match(/../g),x=>parseInt(x,16));
export async function check(name,seed=false) {
  const rows=await (await fetch('./'+name)).json(), device=await make(document.querySelector('canvas'));
  let max=0, count=0;
  try {
    for(const [i,row] of rows.entries()) {
      device.submit(BigInt(i+1),hex(row.frame));
      const end=performance.now()+60000;
      let picture;
      while(!picture) {
        if(performance.now()>end) throw Error('readback watchdog');
        await new Promise(requestAnimationFrame);
        for(const reply of decodeReplies(device.poll())) {
          if(reply.body.name==='Readback') picture=reply.body.bytes;
          if(['Fault','Refused'].includes(reply.body.name)) throw Error(JSON.stringify(reply.body));
        }
      }
      const reference=hex(row.picture);
      if(seed) reference.fill(255);
      if(picture.length!==reference.length) throw Error('readback size');
      for(let j=0;j<picture.length;j++) max=Math.max(max,Math.abs(picture[j]-reference[j]));
      count++;
    }
  } finally { device.free(); }
  return {name,count,max};
}`);
const server=Bun.serve({port:0,hostname:'127.0.0.1',async fetch(req){
  const p=new URL(req.url).pathname, file=resolve(dist,'.'+(p==='/'?'/index.html':p));
  if(!file.startsWith(dist+'/')||!await Bun.file(file).exists()) return new Response('',{status:404});
  return new Response(Bun.file(file),{headers:{'Content-Type':file.endsWith('.mjs')?'text/javascript':file.endsWith('.wasm')?'application/wasm':file.endsWith('.json')?'application/json':'text/html'}});
}});
const selected=choose({needs:['gpu']});assert(!selected.unavailable,selected.unavailable);
const {chromium}=await import('playwright-core');
const browser=await chromium.launch({executablePath:selected.executable,headless:true,args:['--enable-unsafe-webgpu']});
try {
  const page=await browser.newPage();await page.goto(`http://127.0.0.1:${server.port}/`);
  let frames=0;
  for(const name of cases) {
    const r=await page.evaluate(async name=>(await import('./check.mjs')).check(name),name);
    assert(r.max<=2,JSON.stringify(r));frames+=r.count;console.log(JSON.stringify(r));
  }
  const seed=await page.evaluate(async ()=>(await import('./check.mjs')).check('range-cycle.json',true));
  assert(seed.max>2,'pixel seed must fail');
  console.log(JSON.stringify({cases:cases.length,frames,seed:'refused'}));
} finally {await browser.close();server.stop(true);}
