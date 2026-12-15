import {expect} from 'bun:test';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';

const source = `component App:
  state count = 0
  action open:
    showModal("settings")
  action zoom:
    count = count + 1
  view:
    column:
      button "Open" press=open
      button "Read help" aria-controls="instructions"
      text "${'Use the preview controls to zoom in or out. '.repeat(12)}" id="instructions" role="tooltip" popover="manual" max-width=160
      dialog id="settings":
        button "Zoom out" testId="zoom" aria-controls="visual" aria-keyshortcuts="Control+Z Meta+Z" press=zoom
        text "Zoom out" id="visual" role="tooltip" popover="manual"
        button "Help" testId="help" aria-describedby="detail"
        text "Changes the preview scale" id="detail" role="tooltip" popover="manual"
        text count.toString() testId="count"
`;

export async function shortcutHints(build, visit) {
  const app = {name:'Hints', app:{id:'dev.exact.hints',name:'Hints'}, web_shortcuts:{}, web_tooltips:{
    dismiss_on_keydown:true, placement:'below', viewport_inset:12, show_shortcuts:true,
  }};
  const publish = (name, manifest) => build(name, source, false, {'app.json':JSON.stringify(manifest)});
  const {result,out} = publish('shortcut-hints', app);
  expect(result.exitCode, result.stdout.toString()).toBe(0);
  for (const [platform, chord, label] of [['MacIntel','Meta+z','⌘Z'],['Win32','Control+z','Ctrl+Z']]) {
    await visit(readFileSync(join(out,'index.html'),'utf8'), async (page, url) => {
      await page.addInitScript(value => Object.defineProperty(navigator,'platform',{get:()=>value}), platform);
      page.setDefaultTimeout(1200);
      await page.goto(url.href);
      await page.clock.install();
      await page.clock.pauseAt(new Date(Date.now()+1000));
      const button = page.getByTestId('zoom'), open = page.locator('[role=tooltip]:popover-open');
      const cdp = await page.context().newCDPSession(page);
      const accessible = async id => {
        const {root} = await cdp.send('DOM.getDocument');
        const {nodeId} = await cdp.send('DOM.querySelector',{nodeId:root.nodeId,selector:'[data-testid='+id+']'});
        const {nodes} = await cdp.send('Accessibility.getPartialAXTree',{nodeId,fetchRelatives:false});
        return [nodes[0].name?.value,nodes[0].description?.value ?? ''];
      };
      const opener=page.getByRole('button',{name:'Open'});
      await opener.focus();
      await page.keyboard.press('Enter');
      await page.clock.runFor(180);
      expect(await open.count()).toBe(1);
      expect(await accessible('zoom')).toEqual(['Zoom out','']);
      expect(await accessible('help')).toEqual(['Help','Changes the preview scale']);
      expect(await open.evaluate(n=>getComputedStyle(n,'::after').content)).toBe(JSON.stringify(label));
      let target=await button.boundingBox(), box=await open.boundingBox();
      expect(box.y).toBeGreaterThanOrEqual(target.y+target.height);
      expect(box.x).toBeGreaterThanOrEqual(12);
      await page.keyboard.press(chord);
      expect(await page.getByTestId('count').textContent()).toBe('1');
      expect(await open.count()).toBe(0);
      expect(await button.evaluate(n=>n===document.activeElement)).toBe(true);
      for (const delay of [180,0]) {
        await page.getByTestId('help').focus();
        await button.focus();
        await page.clock.runFor(delay);
        expect(await open.count()).toBe(delay ? 1 : 0);
        await page.keyboard.press('Escape');
        expect(await page.locator('dialog:modal').count()).toBe(0);
        expect(await opener.evaluate(n=>n===document.activeElement)).toBe(true);
        if (delay) await page.keyboard.press('Enter');
      }
      await page.addStyleTag({content:'dialog{inset:auto auto 0 0;margin:0} dialog [data-testid=zoom]{position:absolute;left:0;bottom:0}'});
      await opener.press('Enter');
      const edge=await button.boundingBox();
      await page.mouse.move(edge.x+2,edge.y+edge.height/2);
      await page.clock.runFor(380);
      box=await open.boundingBox();
      target=await button.boundingBox();
      expect(box.y+box.height).toBeLessThanOrEqual(target.y);
      expect(box.x).toBe(12);
    });
  }

  await visit(readFileSync(join(out,'index.html'),'utf8'), async (page, url) => {
    await page.setViewportSize({width: 320, height: 150});
    await page.goto(url.href);
    await page.clock.install();
    const anchor = page.getByRole('button', {name:'Read help'});
    const tip = page.locator('[role=tooltip]:popover-open');
    await anchor.hover();
    await page.clock.runFor(380);
    const small = await tip.boundingBox();
    expect(small.y).toBeGreaterThanOrEqual(12);
    expect(small.y + small.height).toBeLessThanOrEqual(138);
    expect(small.width).toBeLessThanOrEqual(160);
    await page.mouse.move(319,149);
    await page.setViewportSize({width:320, height:800});
    await anchor.hover();
    await page.clock.runFor(380);
    expect((await tip.boundingBox()).height).toBeGreaterThan(small.height);
  });
}

export async function followingHints(build, visit) {
  const manifest = {name:'Hints', app:{id:'dev.exact.hints',name:'Hints'}, web_tooltips:{
    focus_delay_ms:100, hover_delay_ms:380, follow_on_resize:true, pointer_center_max_width:160,
    placement:'below', viewport_inset:6, dismiss_on_keydown:true,
  }};
  const {result,out} = build('following-hints', source.replace('Use the preview controls to zoom in or out. '.repeat(12), 'Fit graph'), false, {'app.json':JSON.stringify(manifest)});
  expect(result.exitCode, result.stdout.toString()).toBe(0);
  await visit(readFileSync(join(out,'index.html'),'utf8'), async (page, url) => {
    await page.setViewportSize({width:800,height:600});
    await page.goto(url.href);
    await page.addStyleTag({content:'button[aria-controls]{width:160px;margin-left:15vw;padding:0;border:0}'});
    await page.clock.install();
    await page.clock.pauseAt(new Date(Date.now()+1000));
    const tip = page.locator('[role=tooltip]:popover-open');
    const center = async (anchor, offset) => {
      const box = await tip.boundingBox(), target = await anchor.boundingBox();
      expect(Math.abs(box.x + box.width / 2 - (target.x + (offset ?? target.width / 2)))).toBeLessThan(1);
      expect(box.y).toBeGreaterThanOrEqual(target.y + target.height);
      expect(box.x).toBeGreaterThanOrEqual(6);
    };
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    const change = async text => tip.evaluate((node, text) => new Promise(resolve => {
      const observer = new ResizeObserver(() => {
        observer.disconnect();
        resolve();
      });
      observer.observe(node);
      node.textContent = text;
    }), text);
    const update = async (anchor, offset) => {
      await change('Saved the updated graph');
      await center(anchor, offset);
      await change('OK');
      await center(anchor, offset);
    };
    for (const modal of [false,true]) {
      const anchor = modal ? page.getByTestId('zoom') : page.getByRole('button',{name:'Read help'});
      if (modal) await page.getByRole('button',{name:'Open'}).press('Enter');
      else {
        await page.keyboard.press('Tab');
        await page.keyboard.press('Tab');
      }
      await page.clock.runFor(99);
      expect(await tip.count()).toBe(0);
      await page.clock.runFor(1);
      await center(anchor);
      await anchor.evaluate(n=>n.style.transform='translateX(74px)');
      await page.clock.runFor(50);
      await center(anchor);
      expect(await anchor.evaluate(n=>document.activeElement===n)).toBe(true);
      await anchor.evaluate(n=>n.style.transform='');
      await page.clock.runFor(50);
      await center(anchor);
      await page.evaluate(() => {
        window.resized = new Promise(resolve => window.addEventListener('resize', () => resolve(true), {once:true}));
      });
      await page.setViewportSize({width:modal ? 760 : 720,height:600});
      await page.evaluate(() => window.resized);
      expect(await anchor.evaluate(n=>document.activeElement===n)).toBe(true);
      await center(anchor);
      await update(anchor);
      if (modal) {
        await page.keyboard.press('Escape');
        expect(await page.locator('dialog:modal').count()).toBe(0);
        expect(await tip.count()).toBe(0);
      } else {
        await anchor.evaluate(n=>n.blur());
        for (const width of [160,161]) {
          await anchor.evaluate((n,width)=>n.style.width=width+'px',width);
          const box = await anchor.boundingBox();
          await page.mouse.move(box.x+10,box.y+box.height/2);
          await page.clock.runFor(379);
          expect(await tip.count()).toBe(0);
          await page.clock.runFor(1);
          await center(anchor,width===160 ? undefined : 10);
          await update(anchor, width===160 ? undefined : 10);
          await page.mouse.move(1,599);
        }
        for (const left of [0,680]) {
          await anchor.evaluate((node, x) => {
            Object.assign(node.style, {position:'fixed', left:x+'px', top:'500px', margin:'0', width:'40px'});
          }, left);
          await page.mouse.move(left + 20, 510);
          await page.clock.runFor(380);
          await change('The updated graph is now ready to share. '.repeat(4));
          const box = await tip.boundingBox();
          expect(box.width).toBeLessThanOrEqual(160);
          expect(box.y + box.height).toBeLessThanOrEqual(494);
          expect(Math.abs(left ? 714 - box.x - box.width : box.x - 6)).toBeLessThan(1);
          await change('OK');
          expect((await tip.boundingBox()).y).toBeGreaterThan(500);
          await page.mouse.move(300, 599);
        }
        await anchor.hover();
        await page.clock.runFor(380);
        await anchor.evaluate(n=>n.remove());
        expect(await tip.count()).toBe(0);
      }
    }
    expect(errors).toEqual([]);
  });
}
