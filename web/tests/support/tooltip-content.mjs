import {readFileSync} from 'node:fs';
import { expect } from 'bun:test';

export function tooltipFixture() {
  return readFileSync(new URL('../fixtures/tooltip/app.contract', import.meta.url), 'utf8');
}

export async function tooltipContent(page, url) {
  await page.goto(url.href);
  await page.clock.install();
  const open = page.locator('[role=tooltip]:popover-open');
  for (const modal of [false, true]) {
    if (modal) await page.getByRole('button', { name: 'Open' }).click();
    const scope = modal ? page.getByRole('dialog') : page;
    const anchor = scope.getByRole('button', { name: 'One', exact: true });
    const enter = () => anchor.dispatchEvent('pointerover');
    const leave = () => anchor.dispatchEvent('pointerout');
    const change = name => scope.getByRole('button', { name }).evaluate(node => node.click());
    await change('Expand hint');
    await enter();
    await page.clock.runFor(380);
    const size = await open.boundingBox({timeout:1000});
    expect(size.width).toBeLessThanOrEqual(295);
    expect(size.height).toBeGreaterThan(40);
    await leave();
    await enter();
    await change('Clear hint');
    await page.clock.runFor(380);
    expect(await open.count()).toBe(0);
    await anchor.evaluate(node => {
      const tip = document.getElementById(node.getAttribute('aria-describedby'));
      const image = document.createElement('img');
      image.alt = 'Pattern preview';
      image.src = 'data:image/svg+xml,<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"/>';
      tip.append(image);
    });
    await enter();
    await page.clock.runFor(380);
    expect(await open.getByRole('img', {name:'Pattern preview'}).count()).toBe(1);
    await open.locator('img').evaluate(node => node.remove());
    expect(await open.count()).toBe(0);
  }
}

export async function intrinsicWidths(publish, visit) {
  const names = ['max-content', 'fit-content', 'min-content'];
  const row = (name, width) => `      view testId="${name}" ${width}:
        text "Short sample"`;
  const source = ['component App:', '  view:', '    column width=420:',
    ...names.map(name => row(name, `width="${name}"`)), row('numeric', 'width=120'), row('automatic', ''),
    '      button "Show" aria-controls="hint"',
    '      text "A longer hint that wraps within the authored maximum width" id="hint" role="tooltip" popover="manual" width="fit-content" max-width=136',
  ].join('\n');
  await visit(publish('intrinsic-widths', source, false), async (page, url) => {
    await page.goto(url.href);
    const widths = await page.evaluate(names => names.map(name => {
      const box = document.querySelector(`[data-testid="${name}"]`);
      const actual = box.getBoundingClientRect().width;
      box.style.width = name;
      return [actual, box.getBoundingClientRect().width];
    }), names);
    for (const [actual, expected] of widths) {
      expect(actual).toBe(expected);
      expect(actual).toBeLessThan(420);
    }
    expect(widths[2][0]).toBeLessThan(widths[0][0]);
    expect((await page.getByTestId('numeric').boundingBox()).width).toBe(120);
    expect((await page.getByTestId('automatic').boundingBox()).width).toBe(420);
    await page.clock.install();
    await page.getByRole('button', {name:'Show'}).dispatchEvent('pointerover');
    await page.clock.runFor(380);
    const hint = page.locator('#hint:popover-open');
    const bounds = await hint.boundingBox();
    expect(bounds.width).toBeLessThanOrEqual(136);
    expect(bounds.x).toBeGreaterThanOrEqual(0);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(page.viewportSize().width);
    expect(await hint.evaluate(node => node.style.width)).toBe('fit-content');
  });
}
