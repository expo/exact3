import {decodePng} from '../../../tools/browser/png.mjs';
import {expect, test} from 'bun:test';

export function controlAppearance(publish,visit){
  test('only explicitly stepper-free number inputs hide the native spin buttons', async () => {
    const html = publish('numeric-steppers', `component App:
    view:
      column:
        input type="number" aria-label="Default" value="3" width=64 height=30
        input type="number" aria-label="Count" value="3" width=64 height=30 appearance="textfield"
        input type="number" aria-label="Custom" value="3" width=64 height=30 appearance="none" background-color="#eeeeee"
  `, false);
    expect(html.match(/::-webkit-inner-spin-button/g)?.length).toBe(2);
    expect(html.match(/::-webkit-outer-spin-button/g)?.length).toBe(2);
    await visit(html, async (page, url) => {
      await page.goto(url.href);
      for (const name of ['Default','Count','Custom']) {
        const field = page.getByRole('spinbutton', {name});
        expect(await field.evaluate(n=>getComputedStyle(n).width)).toBe('64px');
        expect(await field.getAttribute('data-exact-control') === null).toBe(name === 'Default');
        await field.hover({position:{x:56,y:15}});
        await page.keyboard.press('Tab');
        expect(await field.evaluate(n=>n.matches(':focus-visible'))).toBe(true);
        await page.keyboard.press('ArrowUp');
        expect(await field.inputValue()).toBe('4');
      }
    });
  });

  test('a thumb transitions only its shadow when motion is welcome', async () => {
    const html = publish('thumb-motion', `component App:
  view:
    input type="range" width=140 height=30 min=0 max=10 value=5 aria-label="Amount":
      ::slider-thumb:
        width=10
        background-color="#2244ff"
        box-shadow="0 0 0 1px #000000"
        transition="box-shadow 1000ms linear"
      :hover::slider-thumb:
        box-shadow="0 0 0 6px #ff0000"
      :active::slider-thumb:
        box-shadow="0 0 0 8px #00ff00"
`, false);
    expect(html).toContain('::-moz-range-thumb{transition:box-shadow 1000ms linear}');
    await visit(html, async (page, url) => {
      await page.emulateMedia({reducedMotion:'no-preference'});
      await page.goto(url.href);
      const field = page.getByRole('slider');
      const before = await field.boundingBox();
      // Read only the shadow. Mouse down can also change the input's focus paint.
      const shadow = async () => {
        const {width,height,data} = decodePng(await field.screenshot({animations:'allow'}));
        const center = Math.floor(height/2)*width + Math.floor(width/2);
        return Array.from(data.subarray((center+5)*4,(center+11)*4));
      };
      const idle = await shadow();
      await field.hover();
      const changing = await shadow();
      expect(changing).not.toEqual(idle);
      await page.mouse.move(0,100);
      await page.emulateMedia({reducedMotion:'reduce'});
      await field.hover();
      const hover = await shadow();
      expect(hover.slice(12,15)).toEqual([255,0,0]);
      expect(changing).not.toEqual(hover);
      await page.mouse.down();
      expect((await shadow()).slice(12,15)).toEqual([0,255,0]);
      await page.mouse.up();
      expect((await shadow()).slice(12,15)).toEqual([255,0,0]);
      expect(await field.boundingBox()).toEqual(before);
    });
  }, 15000);

  test.skipIf(process.platform !== 'darwin')('macOS font smoothing matches the browser at double density', async () => {
    const html = publish('font-smoothing', `component App:
  view:
    column width=320 height=64 background-color="#15171d" testId="panel":
      text "VFX Studio" color="#eeeeee" font-size=32 -webkit-font-smoothing="antialiased"
      text "Editor" color="#eeeeee" font-size=16
`, false);
    await visit(html, async (page, url) => {
      const retina = await page.context().browser().newPage({deviceScaleFactor:2});
      try {
        await retina.goto(url.href);
        const panel = retina.getByTestId('panel');
        const title = retina.getByText('VFX Studio');
        const control = retina.getByText('Editor');
        expect(await title.evaluate(n=>getComputedStyle(n).webkitFontSmoothing)).toBe('antialiased');
        expect(await control.evaluate(n=>getComputedStyle(n).webkitFontSmoothing)).toBe('auto');
        const generated = await panel.screenshot();
        await title.evaluate(n=>n.style.webkitFontSmoothing='auto');
        const native = await panel.screenshot();
        await title.evaluate(n=>n.style.webkitFontSmoothing='antialiased');
        expect((await panel.screenshot()).equals(generated)).toBe(true);
        expect(native.equals(generated)).toBe(false);
      } finally {
        await retina.close();
      }
    });
  }, 15000);
}
