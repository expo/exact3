import assert from 'node:assert/strict';

export async function checkSavedKeys(page, open, previous) {
  const keys = () => page.evaluate(() => window.game.then(g => g.settings().keys));
  assert.deepEqual(await keys(), { ...previous, KeyV: 'look', KeyC: 'closeup' });
  const custom = { ...previous, KeyQ: 'jump' };
  await page.evaluate(bindings => window.game.then(g => g.rebind(bindings)), custom);
  await open();
  assert.deepEqual(await keys(), custom);
}

/** Read both the world's publication and the controls it updates on the held page. */
export async function checkStyle(page, settle, advance) {
  const expectStyle = async (look, closeup) => {
    const shown = await page.evaluate(() => ({
      error: document.querySelector('#error').textContent,
      style: window.published.style,
      pressed: [...document.querySelectorAll('[data-look][aria-pressed="true"]')].map(b => b.dataset.look),
      closeup: document.querySelector('#closeup').getAttribute('aria-pressed'),
    }));
    assert.deepEqual(shown, { error: '', style: { look, closeup }, pressed: [String(look)], closeup: String(closeup) });
  };
  await expectStyle(0, false);
  await page.click('#closeup');
  await settle();
  await advance(1);
  await expectStyle(0, true);
  await page.click('[data-look="2"]');
  await settle();
  await advance(1);
  await expectStyle(2, true);
  await page.press('canvas', 'KeyV');
  await advance(1);
  await expectStyle(3, true);
  await page.press('canvas', 'KeyC');
  await advance(1);
  await expectStyle(3, false);
}
