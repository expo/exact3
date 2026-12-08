// Literal selections, presented by both publications, against the published SVGs in Chrome.
import {execFileSync, spawnSync} from 'node:child_process';
import {readFileSync, writeFileSync, existsSync, rmSync, mkdtempSync} from 'node:fs';
import {resolve} from 'node:path';
import {cdpBrowser} from '../../../../tools/browser/launch.mjs';
import {decodePng} from '../../../../tools/browser/png.mjs';
import {publishWeb} from './oracle.mjs';
import {pixelRuntime, pixelDevices} from './runtime.mjs';
const runtime = pixelRuntime();
const root = resolve(import.meta.dir,'../../../..');
const run = (program,args) => execFileSync(program,args,{cwd:root,encoding:'utf8',maxBuffer:1<<28}).trim();
const sim = (...args) => run('xcrun',['simctl',...args]);
const out = resolve(mkdtempSync(resolve(root,'target/parameterized-vector-web-')),'site');
publishWeb('target/parameterized-vector-arguments-chrome',out);
const server = Bun.serve({port:0,fetch(request) {
  const name = new URL(request.url).pathname.replace(/^\//,'') || 'index.html';
  return new Response(Bun.file(resolve(out,name)));
}});
const browser = await cdpBrowser();
const {sessionId} = await browser.page('about:blank');
const send = (method,params={}) => browser.cdp.send(method,params,sessionId);
async function evaluate(expression) {
  const r = await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
  if(r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails));
  return r.result.value;
}
const products = ['development','release'].map(flavor=>JSON.parse(readFileSync(resolve(process.env.EXACT_HOURLY_PRODUCTS ?? resolve(root, 'target/skelios'),`simulator-apple-vectors-argument-pixels-8-${flavor}/product.json`))));
function crop(image,frame,scale) {
  const [x,y,w,h] = frame.map(n=>Math.round(n*scale));
  if(x<0||y<0||x+w>image.width||y+h>image.height) throw Error(`cell outside screen: ${frame}`);
  const data = new Uint8Array(w*h*4);
  for(let r=0;r<h;r++) data.set(image.data.subarray(((y+r)*image.width+x)*4,((y+r)*image.width+x+w)*4),r*w*4);
  return {width:w,height:h,data};
}
function difference(a,b) {
  if(a.width!==b.width||a.height!==b.height) return {fraction:1,mean:255};
  let different=0,sum=0;
  for(let i=0;i<a.data.length;i+=4) {
    const channels=[0,1,2].map(k=>Math.abs(a.data[i+k]-b.data[i+k]));
    if(Math.max(...channels)>64) different++;
    sum+=channels.reduce((a,b)=>a+b,0);
  }
  return {fraction:different/(a.data.length/4),mean:sum/(a.data.length/4*3)};
}
const report=[];
try {
  for(const [scale,deviceType] of pixelDevices) {
    const udid=sim('create',`parameterized-vector-argument-pixels-${scale}`,deviceType,runtime);
    try {
      sim('boot',udid); sim('bootstatus',udid,'-b');
      for(const p of products) sim('install',udid,p.bundle);
      for(const dark of [false,true]) {
        sim('ui',udid,'appearance',dark?'dark':'light');
        await send('Emulation.setDeviceMetricsOverride',{width:400,height:900,deviceScaleFactor:scale,mobile:false});
        await send('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:dark?'dark':'light'}]});
        await send('Page.navigate',{url:`http://localhost:${server.port}/`});
        for(let k=0;k<500;k++) { if(await evaluate(`document.querySelectorAll('svg').length===8`).catch(()=>false)) break; await Bun.sleep(20); }
        const cells=await evaluate(`Array.from(document.querySelectorAll('svg')).map(e=>{e.style.background=matchMedia('(prefers-color-scheme:dark)').matches?'black':'white';const r=e.getBoundingClientRect();return [r.left+scrollX,r.top+scrollY,r.width,r.height]})`);
        if(cells.length!==8) throw Error(`accepted ${cells.length} of 8 SVG cells`);
        const chrome=[];
        for(const [x,y,width,height] of cells) {
          const shot=await send('Page.captureScreenshot',{format:'png',captureBeyondViewport:true,clip:{x,y,width,height,scale:1}});
          chrome.push(decodePng(Buffer.from(shot.data,'base64')));
        }
        const dev=products[0];
        const docs=resolve(sim('get_app_container',udid,dev.identifier,'data'),'Documents');
        rmSync(resolve(docs,'vectors.json'),{force:true});
        const pids=[];
        try {
          const launched=sim('launch',udid,dev.identifier,'--vectors-suite','--vector-arguments','--vector-rows','8','--vector-snapshot',...(dark?['--vector-dark']:[]));
          pids.push([dev.identifier,Number(launched.split(':').at(-1))]);
          for(let k=0;k<1500&&!existsSync(resolve(docs,'vectors.json'));k++) await Bun.sleep(20);
          const native=JSON.parse(readFileSync(resolve(docs,'vectors.json')));
          if(native.frames.length!==8||native.failures.length) throw Error(JSON.stringify(native));
          for(const [index,p] of products.entries()) {
            if(index) { sim('terminate',udid,dev.identifier); const launched=sim('launch',udid,p.identifier);pids.push([p.identifier,Number(launched.split(':').at(-1))]); }
            let compared,matched=0;
            for(let attempt=0;attempt<60&&matched<2;attempt++) {
              const path=resolve(root,`target/parameterized-vector-arguments-${scale}-${dark}-${index}.png`);
              sim('io',udid,'screenshot','--type=png',path);
              const image=decodePng(readFileSync(path));
              compared=native.frames.map((row,i)=>difference(crop(image,row.frame,scale),chrome[i]));
              matched=compared.every(c=>c.fraction<=0.01&&c.mean<=4)?matched+1:0;
              if(matched<2) await Bun.sleep(500);
            }
            const row={scale,dark,publication:index?'release':'development',cells:compared};report.push(row);console.log(JSON.stringify(row));
            if(matched<2) throw Error('literal selections disagree with Chrome');
          }
        } finally { for(const [id] of pids) spawnSync('xcrun',['simctl','terminate',udid,id]); }
      }
    } finally { spawnSync('xcrun',['simctl','shutdown',udid]);spawnSync('xcrun',['simctl','delete',udid]); }
  }
} finally {
  await browser.close();server.stop(true);rmSync(resolve(out,'..'),{recursive:true,force:true});
  writeFileSync(resolve(root,'target/parameterized-vector-argument-pixels.json'),JSON.stringify(report,null,2));
}
