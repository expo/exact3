import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {publication} from '../routes-publication.mjs';
import {siteFor} from '../routes-browser.mjs';
const settle=p=>p.evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');
const read=p=>p.evaluate(`({url:location.pathname+location.search,heading:document.querySelector('[data-testid=heading]')?.textContent,focus:document.activeElement.tagName,scroll:scrollY,loads:performance.getEntriesByType('navigation').length})`);
async function click(p,id,button='left',modifiers=0){
  const point=await p.evaluate(`(()=>{const n=document.querySelector('[data-testid=${id}]');n.scrollIntoView({block:'center'});const b=n.getBoundingClientRect();return {x:b.x+b.width/2,y:b.y+b.height/2}})()`);
  for(const type of ['mousePressed','mouseReleased'])await p.call('Input.dispatchMouseEvent',{type,...point,button,modifiers,clickCount:1});
  await settle(p);
}
export function linksTests({test,tab}){
  test('routed links and visit state use browser entries',async()=>{
    const temporary=mkdtempSync(join(tmpdir(),'exact-links-'));let sites;
    try{
    if(process.env.EXACT_LINKS)sites=JSON.parse(process.env.EXACT_LINKS);
    else{
      const output=join(temporary,'cases.json');
      const child=Bun.spawn(['cargo','test','-q','-p','exact-web-routes-check','links_browser_acceptance','--','--ignored'],{env:{...process.env,EXACT_LINKS_CASES:output},stdout:'inherit',stderr:'inherit'});
      assert.equal(await child.exited,0,'link fixture publication');sites=await Bun.file(output).json();
    }
    if(sites.links){await linkCheck(sites.links,tab);await linkJourney(sites.links,tab);}
    if(sites.linkRelease)await linkCheck(sites.linkRelease,tab);
    // Each seed is refused by the assertion it breaks, not by an earlier failure it causes.
    const linkRefusals={
      'document-reload':'zero document navigate/reload requests',
      'modified-intercepted':'modified click stays in the current page',
      'noncanonical-href':'href uses the route table canonical address',
      'stale-href':'runner location, stack, scene and exact url addresses at 2',
    };
    for(const [name,site]of Object.entries(sites.linkSeeds||{})){
      await assert.rejects(async()=>{await linkCheck(site,tab);await linkJourney(site,tab);},e=>
        e.code==='ERR_ASSERTION'&&e.message.split('\n',1)[0]===linkRefusals[name]);
      console.info('link seed refused: '+name);
    }
    if(sites.navigate)await navigateCheck(sites.navigate,tab);
    for(const [name,site]of Object.entries(sites.navigateSeeds||{})){
      await assert.rejects(()=>navigateCheck(site,tab),e=>e.code==='ERR_ASSERTION');console.info('navigate seed refused: '+name);
    }
    const expected={
      'visit-shown-on-another':'a second visit to the same address starts from its declaration',
      'visit-not-restored':'Forward restores the recreated visit from its entry',
      'unreachable-entry-kept':'push after Back drops the unreachable state entry',
    };
    for(const [mode,check]of [['state',stateCheck],['stateDevelopment',stateCheck],['visit',visitCheck],['visitDevelopment',visitCheck]]){
      if(sites[mode])await check(sites[mode],tab);
      for(const [name,site]of Object.entries(sites.stateSeeds?.[mode]||{})){
        await assert.rejects(()=>check(site,tab),e=>e.code==='ERR_ASSERTION'&&e.message.split('\n',1)[0]===expected[name]);
        console.info(`route state seed refused (${mode}): ${name}, ${expected[name]}`);
      }
    }
    }finally{if(sites?.temporary)rmSync(sites.temporary,{recursive:true,force:true});rmSync(temporary,{recursive:true,force:true});}
  },120000);
}
export async function linkCheck(site,tab){
  const server=publication(site);
  return siteFor(server.handler,async origin=>{
    const p=await tab();try{
      await p.navigate(origin+'/');await settle(p);
      assert.equal(await p.evaluate(`document.querySelector('[data-testid=item-link]').getAttribute('href')`),'/items/a','href uses the route table canonical address');
      await p.evaluate(`self.linkDocument=crypto.randomUUID()`);
      const token=await p.evaluate('linkDocument'),documents=server.documents.length;
      const current=await click(p,'item-link').then(()=>p.evaluate('self.linkDocument')).finally(()=>{
        assert.equal(server.documents.length,documents,'zero document navigate/reload requests');
      });
      assert.equal(current,token,'plain click retains the document');
      assert.equal((await read(p)).url,'/items/a');assert.equal((await read(p)).heading,'Item');
      for(const [button,modifiers]of [['left',process.platform==='darwin'?4:2],['middle',0]]){
        await p.evaluate(`self.modifiedCaptured=false;addEventListener('click',e=>{if(e.metaKey||e.ctrlKey)modifiedCaptured=e.defaultPrevented},{once:true})`);
        await click(p,'about-link',button,modifiers);
        assert.equal((await read(p)).url,'/items/a','modified click stays in the current page');
        assert.equal(await p.evaluate('modifiedCaptured'),false,'modified click is left to the browser');
      }
      for(const attribute of ['target','download']){
        await p.evaluate(`(()=>{self.guardedCapture=null;const a=document.querySelector('[data-testid=about-link]');a.setAttribute(${JSON.stringify(attribute)},${JSON.stringify(attribute==='target'?'_blank':'page.html')});addEventListener('click',e=>guardedCapture=e.defaultPrevented,{once:true})})()`);
        await click(p,'about-link');assert.equal((await read(p)).url,'/items/a',attribute+' stays with the browser');assert.equal(await p.evaluate('guardedCapture'),false);
        await p.evaluate(`document.querySelector('[data-testid=about-link]').removeAttribute(${JSON.stringify(attribute)})`);
      }
      const outside=Bun.serve({port:0,hostname:'127.0.0.1',fetch:()=>new Response('<h1>Outside</h1>',{headers:{'content-type':'text/html'}})});
      try{
        await p.evaluate(`document.querySelector('[data-testid=about-link]').href=${JSON.stringify(outside.url.href)}`);await click(p,'about-link');
        assert.equal(await p.evaluate('location.origin'),outside.url.origin,'another origin uses a document navigation');
        await p.navigate(origin+'/items/a');await settle(p);
      }finally{outside.stop(true);}
      const noScript=await tab();try{
        await noScript.call('Emulation.setScriptExecutionDisabled',{value:true});
        await noScript.navigate(origin+'/items/a');
        assert.equal((await read(noScript)).heading,'Item','no-script target document has the same page');
      }finally{await noScript.close();}
      await p.evaluate('scrollTo(0,400)');await settle(p);const scroll=(await read(p)).scroll;
      await p.evaluate(`document.querySelector('[data-testid=about-link]').click()`);await settle(p);await p.evaluate('navigation.back().finished');await settle(p);
      assert.equal((await read(p)).url,'/items/a');assert.equal((await read(p)).scroll,scroll,'Back restores browser scroll');
      assert.equal((await read(p)).focus,'BODY','Back uses document arrival focus');
      assert.deepEqual(p.errors(),[]);
      console.info('LINK_NAVIGATIONS=0 document loads after click');
    }finally{await p.close();}
  });
}
async function traverse(p,method){
  await p.evaluate(`navigation.${method}().finished`);
  await settle(p);
}

export async function stateCheck(site,tab){
  const server=publication(site);
  return siteFor(server.handler,async origin=>{
    const p=await tab();try{
      await p.navigate(origin+'/items/a');await settle(p);
      const check=async (url,value,step)=>{
        const actual=await p.evaluate(`({
          url:location.pathname,
          value:document.querySelector('[data-testid=value]').textContent,
          slots:navigation.entries().flatMap(entry=>{
            const state=entry.getState();
            return ['kept','visitState'].filter(key=>state&&Object.hasOwn(state,key));
          })
        })`);
        assert.deepEqual(actual,{url,value,slots:[]},step);
      };
      await check('/items/a','0','root slot starts from its declaration');
      await click(p,'increment');
      await check('/items/a','1','root slot accepts an edit');
      await click(p,'next');
      await check('/items/b','1','push preserves the root slot');
      await click(p,'increment');
      await check('/items/b','2','root slot accepts an edit after push');
      await click(p,'increment');
      await check('/items/b','3','root slot accepts the latest edit');
      await traverse(p,'back');
      await check('/items/a','3','Back preserves the root slot');
      await traverse(p,'forward');
      await check('/items/b','3','Forward preserves the root slot');
      await p.reload();await settle(p);
      await check('/items/b','0','reload starts the root slot from its declaration');
      await traverse(p,'back');
      await check('/items/a','0','Back after reload preserves the new root slot');
      const dropped=await p.evaluate('navigation.entries().at(-1).key');
      await click(p,'again');
      await check('/items/b','0','branching push preserves the new root slot');
      assert.equal(await p.evaluate(`navigation.entries().some(e=>e.key===${JSON.stringify(dropped)})`),false,'push after Back drops the unreachable state entry');
      assert.deepEqual(p.errors(),[]);
    }finally{await p.close();}
  });
}

async function visitCheck(site,tab){
  const server=publication(site);
  return siteFor(server.handler,async origin=>{
    const p=await tab();try{
      await p.navigate(origin+'/');await settle(p);
      const home=await p.evaluate('navigation.currentEntry.key');
      const field=`document.querySelector('[data-testid=title]:not([inert] *)')`;
      const draft=()=>p.evaluate(`${field}?.value`);
      const edit=async text=>{
        await p.evaluate(`(()=>{const input=${field};input.focus();input.select();})()`);
        await p.call('Input.insertText',{text});await settle(p);
      };
      await click(p,'push-product');
      assert.equal(await draft(),'','a new visit starts from its declaration');
      await edit('first draft');
      assert.equal(await draft(),'first draft','the visit accepts the edit');
      assert.deepEqual(await p.evaluate(`(()=>{
        const {router,kept}=navigation.currentEntry.getState();
        return kept[router.stack.at(-1)[0]];
      })()`),['first draft'],'the entry records the visit edit');
      await click(p,'tab-search');
      await click(p,'tab-home');
      await edit('latest draft');
      await traverse(p,'back');
      await traverse(p,'back');
      assert.equal(await draft(),'latest draft','Back preserves the live visit edit over the older entry row');
      await traverse(p,'forward');
      await traverse(p,'forward');
      assert.equal(await draft(),'latest draft','Forward preserves the live visit edit');
      await p.evaluate(`navigation.traverseTo(${JSON.stringify(home)}).finished`);await settle(p);
      assert.equal(await draft(),undefined,'Back leaves the product visit');
      await traverse(p,'forward');
      assert.equal(await draft(),'latest draft','Forward restores the recreated visit from its entry');
      await click(p,'push-collection');
      assert.equal(await p.evaluate('location.pathname'),'/collections/a');
      await click(p,'push-product');
      assert.equal(await p.evaluate('location.pathname'),'/products/a');
      assert.equal(await draft(),'','a second visit to the same address starts from its declaration');
      assert.deepEqual(p.errors(),[]);
    }finally{await p.close();}
  });
}

export async function linkJourney(site,tab) {
  const trace=await Bun.file(site+'/links-trace.json').json(),server=publication(site);
  let observations=0;
  return siteFor(server.handler,async origin=>{
    const p=await tab();try {
      await p.navigate(origin+'/');await settle(p);
      const token=await p.evaluate('self.journeyDocument=crypto.randomUUID()'),loads=server.documents.length;
      for(let i=0;i<trace.expected.length;i++){
        const step=trace.steps[i-1];
        if(step?.op==='link'){
          await p.evaluate(`document.activeElement.blur();document.querySelector('[data-testid='+${JSON.stringify(step.id)}+']').click()`);
          await settle(p);
        }else if(step){await click(p,step.id);}
        const actual=await p.evaluate(`(()=>{const f=document.body.routeCheck.frame();return {url:location.pathname+location.search,visits:f.visits,painted:[...new Set([...document.querySelectorAll('[data-k]')].filter(n=>!n.children.length&&n.textContent).map(n=>n.textContent))].sort(),links:Object.fromEntries([...document.querySelectorAll('a[data-testid]')].map(n=>[n.dataset.testid,n.getAttribute('href')]))}})()`);
        const expected=trace.expected[i];
        assert.deepEqual(actual,{url:expected.url,visits:expected.visits,painted:expected.painted,links:expected.links},'runner location, stack, scene and exact url addresses at '+i);observations+=4;
        assert.equal(await p.evaluate('journeyDocument'),token,'journey retains its document');observations++;
        if(step?.op==='link'){assert.equal((await read(p)).focus,'DIV','an unfocused link activation lands on the destination container');observations++;}
        for(const href of new Set(Object.values(expected.links))){
          const cold=await tab();try{
            await cold.navigate(origin+href);await settle(cold);
            assert.equal((await read(cold)).url,href,'cold href opens the named state');
            assert.equal((await read(cold)).heading,href==='/'?'Home':href==='/about'?'About':'Item');
            assert.equal(await cold.evaluate('document.body.routeCheck.frame().url'),href,'cold engine location equals its address');observations+=3;
          }finally{await cold.close();}
        }
      }
      // Cold opens above are the only further document requests.
      assert.equal(await p.evaluate('journeyDocument'),token);assert.deepEqual(p.errors(),[]);
      console.info(`LINK_JOURNEY=${trace.expected.length} frames ${observations} observations`);
    }finally{await p.close();}
  });
}

export async function navigateCheck(site,tab){
  const server=publication(site);
  return siteFor(server.handler,async origin=>{
    const p=await tab();try{
      await p.navigate(origin+'/');await settle(p);
      const token=await p.evaluate('self.navigateDocument=crypto.randomUUID()');
      const trace=await Bun.file(site+'/navigate-trace.json').json();let observations=0;
      for(let i=0;i<trace.expected.length;i++){
        if(i){await p.evaluate(`Promise.allSettled(Object.values(navigation.navigate(${JSON.stringify(trace.steps[i-1].url)})))`);await settle(p);}
        const actual=await p.evaluate(`({url:location.pathname+location.search,visits:document.body.routeCheck.frame().visits,painted:[...document.querySelectorAll('[data-k]')].filter(n=>!n.children.length&&n.textContent).map(n=>n.textContent).sort(),verdict:document.body.exact.verdict})`);
        const expected=trace.expected[i];assert.deepEqual(actual,{url:expected.url,visits:expected.visits,painted:expected.painted,verdict:expected.verdict},'development runner navigate frame '+i);observations+=4;
        assert.equal(await p.evaluate('navigateDocument'),token);assert.equal((await read(p)).focus,i?'DIV':'BODY');observations+=2;
      }
      assert.deepEqual(p.errors(),[]);
      console.info(`NAVIGATE_JOURNEY=${trace.expected.length} frames ${observations} observations`);
      console.info('NAVIGATE=2 accepted locations, 1 refused turn, zero reloads');
    }finally{await p.close();}
  });
}
