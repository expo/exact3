import { assertBunVersion } from '../../game/web/bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { mkdir,copyFile,readFile,readdir,writeFile,unlink } from 'node:fs/promises';
import { resolve } from 'node:path';
import { homedir } from 'node:os';
import { gzipSync } from 'node:zlib';
import { createHash } from 'node:crypto';
import manifest from '../../package.json' with { type: 'json' };
import { testSource } from './tests/access.mjs';
import { fix2Seeds } from './tests/fix2-build.mjs';
const development=process.argv.includes('--development');
const dist=resolve('gpu/ring/dist',development?'development':'.');
export function compactScript(source) {
  assert.equal(`bun@${Bun.version}`, manifest.packageManager, `build ring.mjs with ${manifest.packageManager}`);
  return new Bun.Transpiler({ loader: 'js', target: 'browser', minifyWhitespace: true }).transformSync(source);
}
export function releaseScript(source, compact = compactScript(source)) {
  return gzipSync(compact).length < gzipSync(source).length ? compact : source;
}
async function build() {
await mkdir(`${dist}/tests`,{recursive:true});await mkdir(`${dist}/check`,{recursive:true});await copyFile('gpu/ring/tests/frame-codec.mjs',`${dist}/tests/frame-codec.mjs`);await mkdir(`${dist}/shared`,{recursive:true});
const steps=[];
async function run(args,env={}) {
  // This closed command list is the build-step contract, checked before spawning.
  assert(['rustc','cargo'].includes(args[0]),'no bindings step; fix: use the plain wasm exports');
  steps.push(args);
  const p=Bun.spawn(args,{stdout:'pipe',stderr:'inherit',env:{...process.env,CARGO_BUILD_JOBS:'4',...env}});
  const out=await new Response(p.stdout).text();assert.equal(await p.exited,0,args.join(' '));return out.trim();
}
const sysroot=await run(['rustc','--print','sysroot']);
const remaps=[[homedir(),'/home'],[resolve(process.env.CARGO_HOME??`${homedir()}/.cargo`,'registry'),'/cargo/registry'],[sysroot,'/rust/sysroot'],[resolve('.'),'/src']];
const flags=[...(process.env.CARGO_ENCODED_RUSTFLAGS?.split('\x1f')??[]),...remaps.map(([from,to])=>`--remap-path-prefix=${from}=${to}`)].join('\x1f');
await run(['cargo','build','--manifest-path','gpu/Cargo.toml','-p','exact-gpu-ring-fixture','--release','--target','wasm32-unknown-unknown','--locked'],{CARGO_ENCODED_RUSTFLAGS:flags,CARGO_TARGET_DIR:resolve(`gpu/target/${development?'ring-development':'ring-release'}`),CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS:String(development),CARGO_PROFILE_RELEASE_STRIP:'debuginfo'});
await copyFile(`gpu/target/${development?'ring-development':'ring-release'}/wasm32-unknown-unknown/release/exact_gpu_ring_fixture.wasm`,`${dist}/fixture.wasm`);
const wasm=await WebAssembly.compile(await readFile(`${dist}/fixture.wasm`));
assert.deepEqual(WebAssembly.Module.imports(wasm),[],'fixture has no binding imports');
if(process.argv.includes('--seed-bindings'))await run(['wasm-bindgen']);
const runtime = await readFile('gpu/ring/ring.mjs', 'utf8');
const shipped = development ? runtime : releaseScript(runtime);
await writeFile(`${dist}/ring.mjs`, shipped);
for(const name of ['frame-schema.mjs','command-reader.mjs','page.mjs','worker.mjs'])await copyFile(`gpu/ring/${name}`,`${dist}/${name}`);
await writeFile(`${dist}/tests/ring-test.mjs`,testSource(runtime).replaceAll("from './","from '../").replace("new URL('./fixture.wasm'", "new URL('../fixture.wasm'"));
assert(!/testAccess|mutate_encoded/.test(await readFile(`${dist}/ring.mjs`,'utf8')),'release has no test-only export');
  // Test seam.`));
for(const name of ['worker.mjs','replies.mjs'])await copyFile(`gpu/web/shared/${name}`,`${dist}/shared/${name}`);
await copyFile('gpu/ring/reply-schema.mjs',`${dist}/reply-schema.mjs`);
await copyFile('gpu/web/tests/reply-cases.hex.txt',`${dist}/reply-cases.hex.txt`);
await copyFile('gpu/ring/tests/frame-cases.hex',`${dist}/frame-cases.hex`);
for(const name of ['browser','round','disabled','replies','reply-corpus','worker-test'])await copyFile(`gpu/web/tests/${name}.mjs`,`${dist}/${name}.mjs`);
await copyFile('gpu/ring/tests/device.mjs',`${dist}/check/exact_gpu_web.js`);
for(const name of ['extra','malformed','encoded','profile','session','fix2'])await copyFile(`gpu/ring/tests/${name}.mjs`,`${dist}/${name}.mjs`);
await writeFile(`${dist}/disabled.html`,'<!doctype html><script type="module" src="./disabled.mjs"></script>');
await writeFile(`${dist}/check.html`,'<!doctype html><meta charset="utf-8"><canvas id="page" width="256" height="256"></canvas><canvas id="worker" width="256" height="256"></canvas><script type="module" src="./browser.mjs"></script><script type="module" src="./round.mjs"></script><script type="module" src="./extra.mjs"></script><script type="module" src="./malformed.mjs"></script><script type="module" src="./encoded.mjs"></script>');
async function inspect(directory) {
  for(const entry of await readdir(directory,{withFileTypes:true})) {
    const path=`${directory}/${entry.name}`;
    if(entry.isDirectory())await inspect(path);
    else assert(!(await readFile(path)).includes(Buffer.from(homedir())),`builder home path in ${entry.name}; fix: remap all compiler paths`);
  }
}
const seed=`${dist}/home-path-seed`;
if(process.argv.includes('--seed-home-path'))await writeFile(seed,homedir());
try{await inspect(dist);}finally{if(process.argv.includes('--seed-home-path'))await unlink(seed);}
await fix2Seeds(dist);
await writeFile(`${dist}/build-steps.json`,JSON.stringify(steps,null,2));
console.log(JSON.stringify({build:'plain wasm exports',steps}));
}
export async function sizes() {
  const files={ring:['fixture.wasm','ring.mjs','command-reader.mjs','page.mjs','worker.mjs','reply-schema.mjs','shared/worker.mjs','shared/replies.mjs'],web:['exact_gpu_web_bg.wasm','exact_gpu_web.js','page.mjs','worker.mjs','reply-schema.mjs','shared/worker.mjs','shared/replies.mjs']},out={};
  for(const [implementation,names] of Object.entries(files))out[implementation]=await Promise.all(names.map(async file=>{const bytes=await readFile(`gpu/${implementation}/dist/${file}`);return {file,raw:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex'),gzip:gzipSync(bytes).length,compressor:{name:'Bun node:zlib gzipSync defaults',version:Bun.version}};}));
  return out;
}
if(import.meta.main)await build();
