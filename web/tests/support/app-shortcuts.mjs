import {expect} from 'bun:test';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';

export async function appShortcuts(build, visit, engine, dev) {
  const contract = readFileSync(new URL('../fixtures/shortcuts/app.contract', import.meta.url), 'utf8');
  const manifest = {
    name: 'Shortcuts', app: {id:'dev.exact.shortcuts',name:'Shortcuts'},
    web_shortcuts: {in_editors:['Control+k','Meta+k'], repeat:['ArrowRight','.',','], when_hidden:['next-frame','back-frame']},
  };
  const {result,out} = build('shortcuts-'+engine+'-'+dev, contract, dev, {'app.json': JSON.stringify(manifest)});
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  await visit(readFileSync(join(out,'index.html'),'utf8'), async (page,url) => {
    await page.goto(url.href);
    const button = page.getByTestId('toolbar'), field = page.getByRole('textbox');
    const values = () => page.evaluate(() => ['played','edited','stepped'].map(id =>
      Number(document.querySelector('[data-testid="'+id+'"]').textContent)));
    await page.keyboard.press('Space');
    expect(await values()).toEqual([1,0,0]);
    await button.click();
    await page.keyboard.press('Space');
    expect(await values()).toEqual([2,1,0]);
    await page.keyboard.press('Tab');
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Space');
    expect(await values()).toEqual([2,2,0]);
    await field.focus();
    await page.keyboard.type('a b');
    expect(await field.inputValue()).toBe('a b');
    await page.keyboard.press(process.platform === 'darwin' ? 'Meta+z' : 'Control+z');
    expect(await field.inputValue()).toBe('');
    expect(await values()).toEqual([2,2,0]);
    await page.keyboard.press('Control+k');
    expect(await values()).toEqual([2,3,0]);
    await field.evaluate(n => n.blur());
    await page.keyboard.down('ArrowRight');
    await page.keyboard.down('ArrowRight');
    await page.keyboard.up('ArrowRight');
    expect(await values()).toEqual([2,3,2]);
    await page.keyboard.down('Space');
    await page.keyboard.down('Space');
    await page.keyboard.up('Space');
    expect(await values()).toEqual([3,3,2]);
    const ignored = await page.evaluate(() => {
      const fire = (event, cancel) => {
        if (cancel) document.body.addEventListener('keydown', e => e.preventDefault(), {once:true});
        document.body.dispatchEvent(event);
        return event.defaultPrevented;
      };
      return [fire(new KeyboardEvent('keydown',{key:' ',code:'Space',bubbles:true,cancelable:true,isComposing:true})),
              fire(new KeyboardEvent('keydown',{key:' ',code:'Space',bubbles:true,cancelable:true}),true)];
    });
    expect(ignored).toEqual([false,true]);
    expect(await values()).toEqual([3,3,2]);
    for (const chord of ['.', ',']) {
      await page.keyboard.down(chord);
      await page.keyboard.down(chord);
      await page.keyboard.up(chord);
    }
    await page.keyboard.press('p');
    expect(await values()).toEqual([3,3,6]);
    await field.focus();
    await page.keyboard.press('.');
    expect(await values()).toEqual([3,3,6]);
    await field.evaluate(n => n.blur());
    await page.getByRole('button',{name:'Toggle toolbar'}).click();
    await page.keyboard.press(',');
    expect(await values()).toEqual([3,3,7]);
    await page.keyboard.press('.');
    expect(await values()).toEqual([3,4,7]);
    await page.getByRole('button',{name:'Toggle toolbar'}).click();
    await page.getByRole('button',{name:'Dialog'}).click();
    await page.keyboard.press('Space');
    await page.keyboard.press('.');
    expect(await values()).toEqual([3,5,7]);
  });
}
