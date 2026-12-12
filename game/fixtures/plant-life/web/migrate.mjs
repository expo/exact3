import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { unpack } from '../../../web/store.mjs';
import { checkSavedKeys } from '../tests/style.mjs';

/** Opens the retained prior-build save one day later, keeps before ticking, and opens it again. */
export async function migrate(browser, origin) {
  // The save is kept as hex text, as the tree keeps its other recorded bytes.
  const hex = await readFile(new URL('../tests/fixtures/legacy.keep.hex', import.meta.url), 'utf8');
  const bytes = hex.match(/[0-9a-f]{2}/g).map(pair => parseInt(pair, 16));
  const prior = unpack(Uint8Array.from(bytes)), now = prior.resume.page.at + 86_400_000;
  assert.equal(prior.resume.wall, undefined, 'the fixture predates the host wall mark');
  const page = await browser.newPage();
  await page.addInitScript(now => { Date.now = () => now; }, now);
  await page.route('**/worker.mjs*', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: `Date.now = () => ${now};\n` + await response.text() });
  });
  const open = async () => { await page.goto(`${origin}/index.html?held`); await page.evaluate(() => window.game); };
  try {
    await open();
    await page.evaluate(async bytes => {
      await (await game).close();
      const db = await new Promise((resolve, reject) => { const r = indexedDB.open('exact-game-small-store', 1); r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error); });
      await new Promise((resolve, reject) => { const tx = db.transaction('blobs', 'readwrite'); tx.objectStore('blobs').put(Uint8Array.from(bytes), 'plant-life-garden'); tx.oncomplete = resolve; tx.onerror = () => reject(tx.error); });
      db.close();
    }, bytes);
    await open();
    const kept = await page.evaluate(async () => {
      const g = await game; await g.keep();
      const db = await new Promise(resolve => { const r = indexedDB.open('exact-game-small-store', 1); r.onsuccess = () => resolve(r.result); });
      const bytes = await new Promise(resolve => { const r = db.transaction('blobs', 'readonly').objectStore('blobs').get('plant-life-garden'); r.onsuccess = () => resolve([...r.result]); });
      db.close(); await g.close(); return bytes;
    });
    assert.equal(unpack(Uint8Array.from(kept)).resume.wall, now, 'the next durable keep has a host wall mark');
    await open();
    const result = await page.evaluate(async () => {
      const g = await game; await g.advance(1); await g.draw(1); await g.barrier();
      return { notes: [...document.querySelectorAll('#notes li')].map(li => li.textContent), saved: await g.save() };
    });
    const notes = result.notes.filter(n => n.startsWith('While you were away'));
    assert.equal(notes.length, 1, 'the prior-build garden receives one day exactly once');
    assert.match(notes[0], /^While you were away, 1440 min 0 s passed:/);
    assert.equal(result.saved.wall, now, 'the next capture has a host wall mark');
    await checkSavedKeys(page, open, prior.resume.settings.keys);
    await page.evaluate(async () => { await (await game).close(); });
    return { at: prior.resume.page.at, wall: result.saved.wall, notes: result.notes };
  } finally { await page.close(); }
}
