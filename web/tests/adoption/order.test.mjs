import {afterAll, expect, test} from 'bun:test';
import {observedBrowser} from './observed-browser.mjs';
import {activateLoaded, publications, site} from './sites.mjs';
import {contract} from './shapes.mjs';

const docs = new Map();
function publication(name, doc, mode, source) {
  const key = name+'-'+doc;
  if (!docs.has(key)) docs.set(key, publications({[key]:source}));
  return docs.get(key).dirs.get(key+'/'+mode);
}
afterAll(() => { for (const doc of docs.values()) doc.close(); });

const gestures = ['edit-submit-edit','restored-submit','restored-submit-clear','restored-clear','dialog-controls'];
for (const engine of ['chromium','firefox']) for (const mode of ['release','development']) {
  for (const doc of ['request','split']) for (const act of gestures) {
    test([engine,mode,doc,act].join('/'),async()=>{
      let source=contract({field:'submit',next:act.endsWith('clear')?'clear':'press',transition:'keep'},doc);
      if (act==='dialog-controls') {
        const start=source.indexOf('      input value=draft');
        source=source.slice(0,start)+'      button "Open" commandfor="box" command="show-modal" testId="open"\n'+
          '      dialog id="box" aria-label="Editor"\n'+source.slice(start).trimEnd().replace(/^/gm,'  ')+'\n';
      }
      const origin=site(publication(act,doc,mode,source),'script');
      const browser=await observedBrowser(engine), page=await browser.newPage();
      const field=page.getByTestId('field'), press=page.getByTestId('press');
      try {
        await page.goto(origin.url,{waitUntil:'commit'});
        await origin.requested;
        if (act==='dialog-controls') {
          await page.getByTestId('open').click();
          expect(await page.locator('dialog').evaluate(n=>n.open)).toBe(true);
          await press.click();
        }
        if (act.startsWith('restored')) {
          await field.focus();
          await field.evaluate(n=>{n.value='k';});
        } else await field.fill('k');
        if (act==='restored-clear') await press.click();
        else await field.press('Enter');
        if (act==='restored-submit-clear') await press.click();
        if (act==='edit-submit-edit') await page.keyboard.insertText('a');
        origin.release();
        await page.waitForLoadState();
        const read=id=>page.getByTestId(id).textContent();
        const ordinary=act==='restored-clear'||act==='restored-submit-clear';
        const expected=ordinary
          ? act==='restored-clear'?['','0/0','k','k',1]:['','1/0','','',2]
          : ['k',{'edit-submit-edit':'0/1','restored-submit':'0/1','dialog-controls':'1/1'}[act],
            act==='edit-submit-edit'?'ka':'k',act==='edit-submit-edit'?'ka':'k',1];
        expect([await read('submitted'),await read('counts'),await read('model'),await field.inputValue(),
          origin.counts().scripts]).toEqual(expected);
      } finally { origin.close(); await browser.close(); }
    },15000);
  }

  test([engine,mode,'recreated button markup'].join('/'),async()=>{
    const source=contract({field:'none',next:'press',transition:'keep'},'request')
      .replace('state editing = false','state editing = true')
      .replace('  action press:','  action toggle:\n    editing = !editing\n  action press:')
      .replace('      button "Press"', '      button "Toggle" press=toggle testId="toggle"\n      if editing:\n        button "Press"');
    const origin=site(publication('button','recreated',mode,source));
    const browser=await observedBrowser(engine), page=await browser.newPage();
    try {
      await page.goto(origin.url);
      const press=page.getByTestId('press'), toggle=page.getByTestId('toggle');
      const markup=()=>press.evaluate(n=>[n.innerHTML,...n.getAttributeNames().sort().map(k=>[k,n.getAttribute(k)])]);
      const cold=await markup();
      await toggle.click();
      expect(await press.count()).toBe(0);
      await toggle.click();
      expect(await markup()).toEqual(cold);
    } finally {origin.close();await browser.close();}
  },15000);

  for(const kind of ['check','choice'])test([engine,mode,'choice between presses',kind].join('/'),async()=>{
    const source=contract({field:'enabled',next:kind,transition:'keep'},'request').replace('    editing = true',
      '    editing = true\n    submitted = submitted + '+(kind==='check'?'`${checked}`':'choice'));
    const origin=site(publication(kind,'presses',mode,source),'script');
    const browser=await observedBrowser(engine),page=await browser.newPage(),control=page.getByTestId('discrete');
    try{
      await page.goto(origin.url,{waitUntil:'commit'});await origin.requested;
      await page.getByTestId('press').click();
      if(kind==='check')await control.check();else await control.press('End');
      await page.getByTestId('press').click();
      origin.release();await page.waitForLoadState();
      expect([await page.getByTestId('submitted').textContent(),await page.getByTestId('choices').textContent()])
        .toEqual(kind==='check'?['falsetrue','true/a']:['ab','false/b']);
    }finally{origin.close();await browser.close();}
  },15000);

  for (const kind of ['choice','check']) for (const act of ['load','press','change after press','held image','image deadline']) test([engine,mode,'shipping Back',kind,act].join('/'),async()=>{
    const press=act==='press'||act==='change after press', image=act==='held image'||act==='image deadline';
    let source=contract({field:'none',next:kind,transition:'keep'},'request');
    source=source.replace('    editing = true', '    editing = true\n    submitted = '+(kind==='check'?'`${checked}`':'choice')).replace('component App','source read(id: number) as shape number[]\n  url "https://rows.example/list/{id}"\ncomponent App')
      .replace('  state started','  resource rows = read(0) as shape number[] else empty()\n  state started')+
      '      text `${rows.length}` testId="loaded"\n'+'      text "."\n'.repeat(1200);
    const origin=site(publication(kind,'back',mode,source),press?'back-loaded':image?'back-image':'back-stream');
    const browser=await observedBrowser(engine,engine==='firefox'?{firefoxUserPrefs:{
      'browser.sessionhistory.max_total_viewers':0,'fission.bfcacheInParent':false}}:{});
    const page=await browser.newPage(), control=page.getByTestId('discrete');
    try {
      await page.addInitScript(({supply,image})=>{
        const current=()=>{
          const n=document.querySelector('[data-testid=discrete]');
          return n?.type==='checkbox'?n.checked:n?.value;
        };
        window.phases={};
        if(!image)window.onScriptArrival=()=>{
          window.earlyAdoption=new Promise(done=>setTimeout(()=>{
            done(!!document.querySelector('[data-testid=discrete]')._control);
          },30));
        };
        if(image){
          window.choiceWrites=[];
          for(const [proto,key] of [[HTMLInputElement.prototype,'checked'],[HTMLSelectElement.prototype,'selectedIndex']]){
            const prop=Object.getOwnPropertyDescriptor(proto,key);
            Object.defineProperty(proto,key,{...prop,set(value){
              if(this.dataset.testid==='discrete')choiceWrites.push([current(),value]);
              prop.set.call(this,value);
            }});
          }
          addEventListener('load',()=>{phases.load=current();});
          document.addEventListener('readystatechange',()=>{
            if(document.readyState==='interactive')phases.interactive=current();
          });
          addEventListener('DOMContentLoaded',()=>{
            phases.dom=current();
            setTimeout(()=>{
              phases.task=current();
              setTimeout(()=>{phases.nextTask=current();});
            });
          });
        }
        addEventListener('pageshow',e=>{
        if(performance.getEntriesByType('navigation')[0]?.type!=='back_forward')return;
        const n=document.querySelector('[data-testid=discrete]');
        if(image)phases.show=current();
        if(supply){
          if(n.type==='checkbox')n.checked=sessionStorage.choice==='true';
          else n.value=sessionStorage.choice;
        }
        window.recreated=!e.persisted;
      });},{supply:engine==='firefox'&&!image,image});
      await page.goto(origin.url);
      if(kind==='check')await control.check();else await control.selectOption('b');
      await control.evaluate(n=>sessionStorage.choice=n.type==='checkbox'?n.checked:n.value);
      await page.goto(origin.url+'outside');
      await page.goBack({waitUntil:'commit'});
      await origin.requested;
      let adoptedBeforeRestore=false;
      if(image){
        await origin.imageRequested;
        const queued=act==='held image';
        const shown=()=>control.evaluate(n=>n.type==='checkbox'?n.checked:n.value);
        let atPress;
        if(queued){atPress=await shown();await page.getByTestId('press').click();}
        origin.release();
        if(queued)origin.finish();
        await page.waitForFunction(()=>window.scriptArrived,null,{timeout:3500});
        // On the deadline row both end-of-document and the image stay on the wire.
        const delivered=await page.waitForFunction(()=>document.querySelector('[data-testid=discrete]')._control===1,null,{timeout:1000}).then(()=>true,()=>false);
        if(!queued){atPress=await shown();await page.getByTestId('press').click();}
        const held=await page.evaluate(()=>[document.readyState,document.querySelector('[data-testid=submitted]').textContent,
          document.querySelector('[data-testid=choices]').textContent]);
        const writesWhileHeld=await page.evaluate(()=>choiceWrites);
        origin.finish();
        await page.waitForFunction(()=>window.phases.nextTask!==undefined);
        const nativeWhileHeld=await control.evaluate(n=>n.type==='checkbox'?n.checked:n.value);
        origin.releaseImage();await page.waitForLoadState();
        const restored=engine==='chromium',cold=kind==='check'?false:'a',value=restored?(kind==='check'?true:'b'):cold;
        const settled=restored?(kind==='check'?'true/a':'false/b'):'false/a';
        expect({delivered,held,settled:await page.getByTestId('choices').textContent(),phases:await page.evaluate(()=>window.phases),
          nativeWhileHeld,recreated:await page.evaluate(()=>window.recreated)})
          .toEqual({delivered:true,held:[queued?'interactive':'loading',String(atPress),queued?settled:'false/a'],
            settled,phases:{interactive:cold,dom:cold,task:cold,nextTask:value,load:value,show:value},nativeWhileHeld:value,recreated:true});
        expect([undefined,queued?value:cold]).toContain(writesWhileHeld[0]?.[0]);
        if(!queued)expect(writesWhileHeld).toEqual([]);
        return;
      }
      if(press){
        await page.waitForLoadState();
        expect(await control.evaluate(n=>n.type==='checkbox'?n.checked:n.value)).toBe(kind==='check'?true:'b');
        await page.getByTestId('press').click();
        if(act==='change after press'){
          if(kind==='check')await control.uncheck();else await control.press('Home');
        }
        await activateLoaded(page);
      }else{
        origin.release();
        // Let the shipping startup task run while the parser still awaits the document's end.
        await page.waitForFunction(()=>window.scriptArrived,null,{timeout:3500});
        adoptedBeforeRestore=await page.evaluate(()=>window.earlyAdoption);
        origin.finish();
        await page.waitForLoadState();
      }
      await page.waitForFunction(()=>document.querySelector('[data-testid=discrete]')._control===1);
      expect(await page.evaluate(()=>window.recreated)).toBe(true);
      expect([adoptedBeforeRestore,await page.getByTestId('choices').textContent(),await page.getByTestId('submitted').textContent()])
        .toEqual([false,act==='change after press'?'false/a':kind==='check'?'true/a':'false/b',press?(kind==='check'?'true':'b'):'']);
    } finally {origin.close();await browser.close();}
  },15000);

  for (const editor of ['single','shared']) for (const order of ['input-end','end-beforeinput-input','abandoned','unmarked-input']) {
    test([engine,mode,editor,order].join('/'),async()=>{
      const source=contract({field:'enabled',next:'press',transition:'keep'},'request')+
        (editor==='shared'?'      input type="checkbox" checked=checked change=check aria-label="Check"\n':'');
      const origin=site(publication(editor,'composition',mode,source));
      const browser=await observedBrowser(engine), page=await browser.newPage(), field=page.getByTestId('field');
      try {
        await page.goto(origin.url);
        await field.evaluate((n,order)=>{
          n.focus();
          const composition=type=>n.dispatchEvent(new CompositionEvent(type,{bubbles:true}));
          const input=(type,isComposing)=>n.dispatchEvent(new InputEvent(type,{bubbles:true,isComposing}));
          composition('compositionstart');
          n.value='k';
          if(order==='end-beforeinput-input') {
            composition('compositionend');input('beforeinput',false);input('input',false);
          } else {
            input('input',true);
            if(order==='input-end')composition('compositionend');
            if(order==='abandoned')n.blur();
            if(order==='unmarked-input')input('input',false);
          }
        },order);
        await page.getByTestId('press').click();
        expect([await page.getByTestId('counts').textContent(),await field.inputValue()]).toEqual(['1/0','k']);
      } finally {origin.close();await browser.close();}
    },15000);
  }
}
