import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile, writeFile,copyFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { chromium as chooseChromium, listenOn } from '../../tools/browser/launch.mjs';
import { qualify, adaptersIn } from '../web/tests/qualification.mjs';
import { measureInBrowsers, treeStatus, unchangedTree } from './tests/blocks-run.mjs';
const record=process.argv.includes('--record'), initialStatus=await treeStatus();
const seed=process.argv.includes('--seed')?process.argv[process.argv.indexOf('--seed')+1]:'';
const seeds=['wrong-clear','worker-clear','out-of-order','replay','reply-truncated','stale-handle','lost-write','no-webgpu','whole-buffer','early-drop','idle-poll','recovery-consumed','live-recovery','detach-ignored','resize-ignored','lost-attachments','codec-field','leak-refused','indexed-strip','resolve','depth-only','early-upload','copy-upload','copy-texture','excess-calls','reader-field','reader-allocation','malformed-partial','encoded-rescan','encoded-foreign','encoded-leak','encoded-fault','encoded-retirement','session-pipeline'];
assert(!seed||seeds.includes(seed),'unknown seed');
const first=JSON.parse(await readFile('gpu/ring/size-ledger.json','utf8'));
const second=JSON.parse(await readFile('gpu/ring/measurement-pass2.json','utf8'));
const report={seed,secondThresholds:second.thresholds,firstThresholds:first.thresholds,thresholds:{bytes:{bound:40000},steady:{bound:'ring median <= web median'},draws2000:{bound:'ring median <= web median'},bindings:{bound:0}},checks:[]};
async function run(args,env={}) { const p=Bun.spawn(args,{stdout:'inherit',stderr:'inherit',env:{...process.env,CARGO_BUILD_JOBS:'4',...env}}); assert.equal(await p.exited,0,args.join(' ')); }
if(process.argv.includes('--seeds')) {
  const results=[];
  for(const mutation of seeds) {
    const p=Bun.spawn(['bun','gpu/ring/check.mjs','--seed',mutation],{stdout:'pipe',stderr:'pipe'});
    const [out,err,status]=await Promise.all([new Response(p.stdout).text(),new Response(p.stderr).text(),p.exited]);
    const failure=err.split('\n').findLast(line=>line.startsWith('{"status":"FAIL"'));
    assert.equal(status,1,`${mutation} must fail the same acceptance path`);
    assert(failure,`${mutation}: missing refusal: ${err}`);
    const reason=JSON.parse(failure).reason;
    assert(!/Module not found|Cannot find module|cargo.*101|TimeoutError|blocks.test.mjs|frozen design/.test(reason),`${mutation}: infrastructure failed instead`);
    results.push({seed:mutation,status:'REFUSED',reason:reason.split('\n')[0]});
    console.log(JSON.stringify(results.at(-1)));
  }
  if(record)await writeFile('gpu/ring/dist/seeds.json',JSON.stringify(results,null,2));
  if(!record)unchangedTree(initialStatus,await treeStatus());process.exit(0);
}
let browser,server;
try {
  await run(['bun','gpu/ring/tests/blocks.test.mjs']);
  await run(['bun','test','gpu/ring/tests/reply-corpus.test.mjs','gpu/ring/tests/version5-legacy.test.mjs']);
  await run(['bun','gpu/ring/tests/session.test.mjs']);
  await run(['bun','gpu/ring/tests/session.test.mjs','--seeds']);
  await run(['bun','gpu/ring/build.mjs']);
  await run(['bun','gpu/ring/build.mjs','--development']);
  await run(['bun','gpu/device/generate-reader.mjs','--check']);
  const {exportsCheck}=await import('./tests/exports.mjs');await exportsCheck();
  await run(['bun','gpu/ring/tests/bytes.test.mjs']);
  const {codec}=await import('./tests/codec.mjs'); report.codec=await codec(seed);
  const {readerCheck}=await import('./tests/reader.mjs');report.generatedHotCases=await readerCheck(seed);
  await run(['bun','gpu/web/build.mjs']);
  await run(['bun','gpu/web/build.mjs','--check']);
  if(process.argv.includes('--functional')) await run(['bun','gpu/ring/tests/wire-browser.mjs']);
  await run(['bun','gpu/ring/tests/artifacts.test.mjs']);
  await run(['bun','gpu/ring/tests/compression.test.mjs']);
  await run(['bun','gpu/ring/tests/compression.test.mjs','--seeds']);
  await run(['cargo','test','--manifest-path','gpu/Cargo.toml','-p','exact-gpu-web-fixture','--test','record'],{GPU_WEB_RECORD:resolve('gpu/ring/dist')});
  for(const name of ['scene','draw','wrong-clear'])await copyFile(`gpu/ring/dist/${name}.bin`,`gpu/ring/dist/development/${name}.bin`);
  server=createServer(async(req,res)=>{
    const u=new URL(req.url,'http://localhost'), web=u.pathname.startsWith('/web/'), measurement=u.pathname.startsWith('/measurement/');
    if(u.pathname==='/measure.html'){res.setHeader('Content-Type','text/html');res.end('<!doctype html><meta charset=\"utf-8\">');return;}
    const base=resolve(measurement?'gpu/ring/tests':web?'gpu/web/dist':'gpu/ring/dist');
    const file=resolve(base,'.'+(measurement?u.pathname.slice(12):web?u.pathname.slice(4):u.pathname));
    if(!file.startsWith(base+'/')) {res.writeHead(403).end();return;}
    try {res.setHeader('Content-Type',file.endsWith('.wasm')?'application/wasm':/\.(mjs|js)$/.test(file)?'text/javascript':file.endsWith('.html')?'text/html':'application/octet-stream');res.end(await readFile(file));} catch{res.writeHead(404).end();}
  });
  const port=await listenOn(server,0), origin=`http://127.0.0.1:${port}`;
  const choice=chooseChromium({needs:['gpu']}); if(choice.unavailable) throw Error(choice.unavailable);
  const {chromium}=await import('playwright-core');
  if(process.argv.includes('--measure')||process.argv.includes('--measurement-smoke')) {
    const measured=await measureInBrowsers(chromium,choice,origin,process.argv.includes('--measurement-smoke'));
    server.close();if(!record)unchangedTree(initialStatus,await treeStatus());process.exit(measured.thresholds&&Object.values(measured.thresholds).some(t=>t.verdict==='MISSED')?1:0);
  }
  browser=await chromium.launch({executablePath:choice.executable,headless:true,args:['--enable-unsafe-webgpu']});
  report.chromium=browser.version();
  if(process.argv.includes('--fix2')) {
    const page=await browser.newPage();await page.goto(origin+'/check.html');
    const results=await page.evaluate(async()=> (await import('./fix2.mjs')).fix2Checks());
    console.log(JSON.stringify(results));
    assert(results.every(r=>r.status==='PASS'),'fix round 2 acceptance');
    console.log(JSON.stringify(await page.evaluate(async()=> (await import('./fix2.mjs')).fix2SeedChecks())));
    await page.close();await browser.close();server.close();process.exit(0);
  }
  const errors=[];
  async function checkedPage(){
  const page=await browser.newPage({viewport:{width:800,height:600},deviceScaleFactor:1});
  page.on('pageerror',e=>errors.push(e.message));
  await page.exposeFunction('snapshotSurfaces',async(phase,sides)=>{
    for(const [i,side] of sides.entries()) {
      const png=await page.locator(`#surface${i+1}`).screenshot();
      const result=await page.evaluate(async data=>{
        const bitmap=await createImageBitmap(new Blob([Uint8Array.from(atob(data),c=>c.charCodeAt(0))],{type:'image/png'}));
        const c=new OffscreenCanvas(bitmap.width,bitmap.height),ctx=c.getContext('2d'); ctx.drawImage(bitmap,0,0);
        const b=ctx.getImageData(0,0,c.width,c.height).data, counts=[0,0,0,0];
        for(let j=0;j<b.length;j+=4) counts[b[j+2]||b[j+3]!==255||b[j]&&b[j+1]?3:b[j]?1:b[j+1]?2:0]++;
        return {width:c.width,height:c.height,counts};
      },png.toString('base64'));
      assert.equal(result.width,side); assert.equal(result.height,side); assert.equal(result.counts[3],0);
      for(const [j,n] of [52736,9600,3200].entries()) assert(Math.abs(result.counts[j]-n*(side/256)**2)<=64,`${phase} screenshot`);
      (report.surfaces??=[]).push({phase,...result});
    }
  });
  return page;}
  let page;report.builds={};
  if(process.argv.includes('--profile')) {
    page=await checkedPage();await page.goto(origin+'/check.html');
    report.profile=await page.evaluate(async()=>{const {profile}=await import('./profile.mjs');return profile();});
    if(record)await writeFile('gpu/ring/dist/profile.json',JSON.stringify(report.profile,null,2));console.log(JSON.stringify(report.profile));
    await page.close();await browser.close();server.close();process.exit(0);
  }
  for(const [mode,path] of [['release',''],['development','/development']]) {
    page=await checkedPage();await page.goto(origin+path+'/check.html');await page.waitForFunction(()=>!!window.extraChecks&&!!window.runChecks&&!!window.roundChecks&&!!window.malformedChecks);
    const result=await page.evaluate(seed=>window.runChecks(seed),seed);
    result.round=await page.evaluate(seed=>window.roundChecks('',seed),seed);
    result.extra=await page.evaluate(seed=>window.extraChecks(seed),seed);
    result.fix2=await page.evaluate(async()=> (await import('./fix2.mjs')).fix2Checks());
    assert(result.fix2.every(r=>r.status==='PASS'),JSON.stringify(result.fix2));
    result.fix2Seeds=await page.evaluate(async()=> (await import('./fix2.mjs')).fix2SeedChecks());
    result.session=await page.evaluate(async seed=> (await import('./session.mjs')).sessionChecks(seed),seed);
    result.encoded=await page.evaluate(seed=>window.encodedChecks(seed),seed);
    result.malformed=await page.evaluate(seed=>window.malformedChecks(seed),seed);
    await page.evaluate(async()=>{const worker=document.querySelector('#worker'),other=document.querySelector('#surface1');other?.removeAttribute('id');worker.id='surface1';await window.snapshotSurfaces('worker',[256]);worker.id='worker';if(other)other.id='surface1';});
    report.builds[mode]=result;
    console.log(JSON.stringify({build:mode,functional:'PASS',malformed:result.malformed}));await page.close();
  }
  report.classification=qualify(adaptersIn(report.builds));assert.deepEqual(errors,[]);
  if(!seed&&!process.argv.includes('--functional')) {
    await browser.close();
    report.measurement=await measureInBrowsers(chromium,choice,origin);
    report.thresholds=report.measurement.thresholds;
    report.sizes=report.measurement.sizes;
  }
  await browser.close();browser=await chromium.launch({executablePath:choice.executable,headless:true,args:['--disable-gpu','--disable-software-rasterizer']});
  const disabled=await browser.newPage();await disabled.goto(origin+'/disabled.html'); await disabled.waitForFunction(()=>!!window.checkDisabled);
  report.noWebGPU={release:await disabled.evaluate(seed=>window.checkDisabled(seed),seed)};
  await disabled.goto(origin+'/development/disabled.html');await disabled.waitForFunction(()=>!!window.checkDisabled);
  report.noWebGPU.development=await disabled.evaluate(seed=>window.checkDisabled(seed),seed);
  if(record)await writeFile('gpu/ring/dist/results.json',JSON.stringify(report,null,2));
  console.log(JSON.stringify({status:'checked',results:'gpu/ring/dist/results.json',thresholds:report.thresholds}));
  if(Object.values(report.thresholds).some(t=>t.verdict==='MISSED'))process.exitCode=1;
} catch(error) { console.error(JSON.stringify({status:'FAIL',seed,reason:error.stack??String(error)}));process.exitCode=1; }
finally {await browser?.close();server?.close();if(!record)unchangedTree(initialStatus,await treeStatus());}
