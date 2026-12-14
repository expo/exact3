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
