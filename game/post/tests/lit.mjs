import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// The same lit frames built natively and as wasm, drawn by the browser's ring.
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile, copyFile, rm } from 'node:fs/promises';
import { resolve } from 'node:path';
const { chromium: choose } = await import('../../../tools/browser/launch.mjs');
import { cargoArtifact } from '../../scripts/artifact.mjs';
const seed = process.argv.includes('--seed-bias');
const dist = resolve('game/target/lit-page');
const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run(args, more = {}) {
  const child = Bun.spawn(args, { stdout: 'inherit', stderr: 'inherit', env: { ...env, ...more } });
  assert.equal(await child.exited, 0, args.join(' '));
}
await mkdir(`${dist}/shared`, { recursive: true });
await run(['cargo','test','--manifest-path','game/Cargo.toml','-p','exact-game-post','--test','suite','--','--exact','lit::native_lit_frames_match_the_look_report'], { LIT_RECORD: `${dist}/native.json` });
await run(['cargo','test','--manifest-path','game/Cargo.toml','-p','exact-game-post','--test','suite','--','--exact','bloom::radiance_threshold_and_order','--ignored'], { BLOOM_RECORD: `${dist}/bloom.json` });
await run(['cargo','test','--manifest-path','gpu/Cargo.toml','-p','exact-gpu-wgpu','--test','render_modes','depth_bias_moves'], { BIAS_RECORD: `${dist}/bias.hex` });
const litModule=await cargoArtifact(['build','--release','--manifest-path','game/Cargo.toml','-p','exact-game-post','--example','lit_wasm','--target','wasm32-unknown-unknown'],{name:'lit_wasm',kind:'example',extension:'wasm'},{env});
const ringModule=await cargoArtifact(['build','--release','--manifest-path','gpu/Cargo.toml','-p','exact-gpu-ring-fixture','--target','wasm32-unknown-unknown'],{name:'exact_gpu_ring_fixture',kind:'cdylib',extension:'wasm'},{env:{...env,CARGO_TARGET_DIR:resolve('gpu/target/lit-ring'),CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS:'true'}});
await copyFile(litModule,`${dist}/lit.wasm`);
await copyFile(ringModule,`${dist}/fixture.wasm`);
for (const name of ['command-reader.mjs','reply-schema.mjs','page.mjs']) await copyFile(`gpu/ring/${name}`,`${dist}/${name}`);
await copyFile('gpu/web/shared/replies.mjs',`${dist}/shared/replies.mjs`);
let ring = await readFile('gpu/ring/ring.mjs','utf8');
if (seed) {
  const before = 'depthBias:d.depth.bias_constant,depthBiasSlopeScale:scalar(d.depth.bias_slope)';
  assert(ring.includes(before));
  ring = ring.replace(before,'depthBias:0,depthBiasSlopeScale:0');
}
await writeFile(`${dist}/ring.mjs`,ring);
await writeFile(`${dist}/index.html`,'<!doctype html><canvas id="target" width="32" height="32"></canvas>');
await writeFile(`${dist}/check.mjs`, `import { make, decodeReplies } from './page.mjs';
const hex = s => Uint8Array.from(s.match(/../g),x=>parseInt(x,16));
const hash = bytes => { let h=0xcbf29ce484222325n; for(const b of bytes) h=BigInt.asUintN(64,(h^BigInt(b))*0x100000001b3n); return h.toString(16); };
async function pixels(bytes) {
  const device=await make(document.querySelector('#target'));
  try {
    device.submit(1n,bytes);
    const end=performance.now()+60000;
    while(performance.now()<end) {
      await new Promise(requestAnimationFrame);
      for(const reply of decodeReplies(device.poll())) {
        const b=reply.body;
        if(b.name==='Readback') return [...b.bytes];
        if(b.name==='Fault'||b.name==='Refused') throw Error(JSON.stringify(b));
      }
    }
    throw Error('readback watchdog');
  } finally { device.free(); }
}
export async function check() {
  const {instance}=await WebAssembly.instantiate(await (await fetch('./lit.wasm')).arrayBuffer(),{});
  const {memory,lit_frames}=instance.exports;
  // Check the initial data only. The compiler's debug names do not ship.
  const data = new TextDecoder().decode(memory.buffer);
  for (const name of ['SceneScale', 'HudRect', 'HudSprite', 'HudText', 'HudNumber']) {
    if (data.includes(name)) throw Error('delivery data retains the sidecar name ' + name);
  }
  const at=lit_frames(), view=new DataView(memory.buffer);
  const end=at+4+view.getUint32(at,true), frames=[];
  for(let p=at+4;p<end;) { const n=view.getUint32(p,true);p+=4;frames.push(new Uint8Array(memory.buffer,p,n).slice());p+=n; }
  const native=(await (await fetch('./native.json')).json()).concat(await (await fetch('./bloom.json')).json()), failures=[], digests=[];
  if (frames.length !== native.length) failures.push('number of frames differs');
  for(const [i,frame] of frames.entries()) {
    const a=hash(frame),b=hash(hex(native[i].frame));digests.push(a);
    if(a!==b) failures.push('frame digest '+i+': '+a+' != '+b);
    const actual=await pixels(frame),expected=hex(native[i].picture);
    const band=Math.max(...actual.map((v,p)=>Math.abs(v-expected[p])));
    if(actual.length!==expected.length||band>2) failures.push('picture '+i+' differs by '+band);
  }
  const biases=(await (await fetch('./bias.hex')).text()).trim().split('\\n');
  for(const [i,frame] of biases.entries()) {
    const got=(await pixels(hex(frame))).slice(24,28),expected=i===0?[0,0,255,255]:[255,0,0,255];
    if(String(got)!==String(expected)) failures.push('depth bias '+i+': '+got+' != '+expected);
  }
  return {frames:digests,biases:biases.length,failures};
}
`);
const server=Bun.serve({ port:0, hostname:'127.0.0.1', async fetch(request) {
  const path=new URL(request.url).pathname, file=resolve(dist,'.'+(path==='/'?'/index.html':path));
  if(!file.startsWith(dist+'/')||!(await Bun.file(file).exists())) return new Response('',{status:404});
  return new Response(Bun.file(file),{headers:{'Content-Type':file.endsWith('.wasm')?'application/wasm':file.endsWith('.mjs')?'text/javascript':'text/html'}});
}});
const selected=choose({needs:['gpu']});assert(!selected.unavailable,selected.unavailable);
const { chromium }=await import('playwright-core');
const browser=await chromium.launch({executablePath:selected.executable,headless:true,args:['--enable-unsafe-webgpu']});
try {
  const page=await browser.newPage();
  await page.goto(`http://127.0.0.1:${server.port}/`);
  const result=await page.evaluate(async()=> (await import('./check.mjs')).check());
  console.log(JSON.stringify({lit:result.failures.length?'FAIL':'PASS',seed,...result}));
  assert.deepEqual(result.failures,[]);
} finally { await browser.close();server.stop(true);await rm(dist,{recursive:true,force:true}); }
