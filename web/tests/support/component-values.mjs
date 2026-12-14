import { expect } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

export async function componentPercent(publish, visit) {
  const html = publish('component-percent', `fn pct(n: number) -> string = \`\${round(n)}%\`
component App:
  state n = 25
  action grow:
    n = 75
  view:
    column:
      Bar(value=n)
      Bar(value=50)
      button "Grow" press=grow
component Bar:
  props:
    value: number
  view:
    column width=200:
      column width=pct(value) height=10 opacity=(value / 100) background-color="red" testId="bar"
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const widths = () => page.getByTestId('bar').evaluateAll(nodes => nodes.map(n => n.getBoundingClientRect().width));
    expect(await widths()).toEqual([50, 100]);
    await page.getByRole('button', {name: 'Grow'}).click();
    expect(await widths()).toEqual([150, 100]);
    expect(await page.getByTestId('bar').evaluateAll(nodes => nodes.map(n => n.style.opacity))).toEqual(['0.75', '0.5']);
  });
}

export async function functionIcons(build, visit) {
  const {result, out} = build('function-icons', `fn choose(n: number) -> string = n == 25 ? "symbol:icon.sunrise" : "symbol:icon.moon"
type Viewport = { width: number, prefersReducedMotion: bool }
component App:
  resource viewport = exactViewport() as shape Viewport
  state n = 25
  action grow:
    n = 75
  view:
    column width=viewport.width:
      image choose(n) width=100 height=30 testId="bar"
      text \`\${n}\`
      button "Grow" press=grow
`, false, {
  "app.forma": "forma chart\nicons\n  icon.sunrise = icon(sf \"sunrise.fill\", svg \"icons/sun-horizon.svg\")\n  icon.moon = icon(sf \"moon.stars.fill\", svg \"icons/moon.svg\")\n",
  "assets/icons/sun-horizon.svg": "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M2 2H22V22H2Z\"/></svg>\n",
  "assets/icons/moon.svg": "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M12 2L22 22H2Z\"/></svg>\n"
  });
  expect(result.exitCode, result.stdout.toString()).toBe(0);
  await visit(readFileSync(join(out, 'index.html'), 'utf8'), async (page, url) => {
    await page.goto(url.href);
    const path = page.getByTestId('bar').locator('path');
    expect(await path.getAttribute('d')).toBe('M2 2H22V22H2Z');
    await page.getByRole('button', {name: 'Grow'}).click();
    expect(await path.getAttribute('d')).toBe('M12 2L22 22H2Z');
  });
}
