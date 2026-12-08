// The actual product's screen is compared with the trial's Chrome oracle.
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { corpusRecords, openCorpus, pixelTolerance, raster } from './oracle.mjs';
import { decodePng } from '../../../../tools/browser/png.mjs';
import { pixelRuntime, pixelDevices } from './runtime.mjs';
const runtime = pixelRuntime();
const root = resolve(import.meta.dir, '../../../..');
const product = JSON.parse(readFileSync(resolve(process.env.EXACT_HOURLY_PRODUCTS ?? resolve(root, 'target/skelios'), 'simulator-apple-vectors-development/product.json')));
const records = corpusRecords('apps/apple-vectors').records;
if (records.length !== 5) throw Error(`expected five records, got ${records.length}`);
const references = ['icon-search', 'icon-plus', 'tree-next', 'icon-chevron', 'tree-square'];
const run = (args) => execFileSync('xcrun', ['simctl', ...args], { encoding:'utf8', maxBuffer:1<<28 }).trim();
function crop(image, frame, scale) {
  const [x,y,w,h] = frame.map(n => Math.round(n*scale));
  const data = new Uint8Array(w*h*4);
  for(let r=0;r<h;r++) data.set(image.data.subarray(((y+r)*image.width+x)*4,((y+r)*image.width+x+w)*4),r*w*4);
  return {width:w,height:h,data};
}
function difference(a,b) {
  if(a.width!==b.width||a.height!==b.height) return {fraction:1,mean:255};
  let sum=0,differ=0;
  for(let i=0;i<a.data.length;i+=4) {
    const channels=[0,1,2].map(k=>Math.abs(a.data[i+k]-b.data[i+k]));
    if(Math.max(...channels)>pixelTolerance.channel) differ++;
    sum+=channels.reduce((a,b)=>a+b,0);
  }
  const pixels=a.data.length/4;
  return {fraction:differ/pixels,mean:sum/(pixels*3)};
}
const page=await openCorpus();
const report=[];
try {
  for(const [scale,type] of pixelDevices) {
    const udid = run(['create', `native-vector-pixels-${scale}`, type, runtime]);
    try {
      run(['boot', udid]);
      run(['bootstatus', udid, '-b']);
      // Wait for the setup notification to clear before capturing the app.
      await Bun.sleep(10000);
      run(['install',udid,product.bundle]);
      for(const dark of [false,true]) {
        await page.scale(scale,dark);
        await page.evaluate(`(() => {
          const ids=${JSON.stringify(references)};
          const sizes=[48,24,48,24,24];
          ids.forEach((id,i)=>{const svg=document.querySelector('[data-testid="'+id+'"]');svg.style.width=sizes[i]+'px';svg.style.height=sizes[i]+'px';});
          document.querySelector('[data-testid="icon-search"]').style.stroke='blue';
          document.querySelector('[data-testid="icon-plus"]').style.color='light-dark(#123456,#abcdef)';
          document.querySelector('[data-testid="tree-next"]').style.fill='light-dark(#346789,#fedcba)';
          const square=document.querySelector('[data-testid="tree-square"]');square.setAttribute('viewBox','0 0 24 24');square.querySelector('path').setAttribute('d','M4 4H20V20H4Z');square.style.fill='green';
        })()`);
        run(['ui',udid,'appearance',dark?'dark':'light']);
        spawnSync('xcrun',['simctl','terminate',udid,product.identifier]);
        const docs=resolve(run(['get_app_container',udid,product.identifier,'data']),'Documents');
        rmSync(resolve(docs,'vectors.json'),{force:true});
        run(['launch',udid,product.identifier,'--vectors-suite','--vector-snapshot',...(dark?['--vector-dark']:[])]);
        for(let n=0;n<1500&&!existsSync(resolve(docs,'vectors.json'));n++) await Bun.sleep(20);
        if(!existsSync(resolve(docs,'vectors.json'))) throw Error('no product readback');
        const native=JSON.parse(readFileSync(resolve(docs,'vectors.json')));
        if(native.frames.length!==12 || native.failures.length) throw Error(JSON.stringify(native));
        const oracle=new Map();
        for(let i=0;i<5;i++) oracle.set(records[i].site,decodePng(await raster(page,references[i])));
        let cells,matched=0,attempt=0;
        // A setup banner must leave two complete matching observations. A persistent
        // product defect still fails; every record and all twelve cells are compared.
        for(;attempt<60&&matched<2;attempt++) {
          const shot=resolve(root,`target/native-vector-product-${scale}-${dark}.png`);
          run(['io',udid,'screenshot','--type=png',shot]);
          const image=decodePng(readFileSync(shot));
          cells=native.frames.map(r=>({site:r.site,...difference(crop(image,r.frame,scale),oracle.get(r.site))}));
          matched=cells.every(c=>c.fraction<=pixelTolerance.fraction&&c.mean<=pixelTolerance.mean)?matched+1:0;
          if(matched<2) await Bun.sleep(500);
        }
        const leg={scale,dark,compared:cells.length,attempts:attempt,cells};report.push(leg);
        console.log(JSON.stringify(leg));
        if(matched<2) throw Error('product pixels disagree with Chrome');
      }
    } finally {
      spawnSync('xcrun', ['simctl', 'shutdown', udid]);
      spawnSync('xcrun', ['simctl', 'delete', udid]);
    }
  }
} finally {
  await page.close();
  writeFileSync(resolve(root,'target/native-vector-product-pixels.json'),JSON.stringify(report,null,2));
}
