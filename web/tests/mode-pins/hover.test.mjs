import { afterAll, beforeAll, expect, test } from 'bun:test';
import { inBrowsers, modePublications } from './publications.mjs';

let sites;
beforeAll(() => { sites = modePublications(process.env.EXACT_MODE_HOVER_PREBUILT); });
afterAll(() => sites?.close());

test('a control hover follows its Forma token while the pointer stays still', async () => {
  await sites.publish('control_hover_token_publications');
  await inBrowsers(async browser => {
    const page = await browser.newPage();
    const color = button => button.evaluate(el => getComputedStyle(el).backgroundColor);
    try {
      for (const dev of [false, true]) {
        await page.setExtraHTTPHeaders({ 'x-mode-fixture': `hover-${dev}` });
        for (const path of ['/', '/other']) {
          await page.emulateMedia({ colorScheme: 'light' });
          await page.goto(new URL(path, sites.server.url).href);
          const tool = page.getByRole('button', { name: /^Tool/ });
          await tool.hover();
          expect(await color(tool)).toBe('rgb(34, 34, 34)');
          await page.mouse.down();
          await page.mouse.up();
          await page.getByRole('button', { name: 'Tool true' }).waitFor();
          expect(await color(tool)).toBe('rgb(68, 68, 68)');
          await page.emulateMedia({ colorScheme: 'dark' });
          expect(await color(tool)).toBe('rgb(187, 187, 187)');
          await tool.focus();
          await page.keyboard.press('Space');
          await page.getByRole('button', { name: 'Tool false' }).waitFor();
          expect(await color(tool)).toBe('rgb(34, 34, 34)');
          const plain = page.getByRole('button', { name: 'Default' });
          await plain.hover();
          expect(await color(plain)).toBe('rgb(34, 34, 34)');
          const disabled = page.getByRole('button', { name: 'Disabled' });
          await disabled.hover();
          expect(await color(disabled)).toBe('rgb(204, 204, 204)');
          const graph = page.locator('[data-testid="graph"]');
          const paint = () => graph.evaluate(el => {
            const s = getComputedStyle(el);
            return [s.outlineStyle, s.outlineWidth, s.outlineColor, s.outlineOffset, s.boxShadow, s.cursor];
          });
          const base = await paint(), box = await graph.boundingBox();
          expect(base[4]).toContain('rgb(51, 51, 51)');
          expect(base[5]).toBe('grab');
          await plain.focus();
          await page.keyboard.press('Tab');
          await graph.hover();
          expect(await paint()).toEqual(['solid','2px','rgb(255, 0, 0)','-2px',base[4],'grab']);
          expect(await graph.boundingBox()).toEqual(box);
          await page.mouse.down();
          expect((await paint())[5]).toBe('grabbing');
          await page.mouse.up();
          await plain.focus();
          expect(await paint()).toEqual(base);
        }
      }
    } finally {
      await page.close();
    }
  });
}, 120000);
