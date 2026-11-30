import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('pins.rs', import.meta.url), 'utf8');
export const world = source.match(/WORLD:.*?=\s*\[([^\]]+)\]/s)[1].match(/0x[0-9a-f]{16}/g).map(h => h.slice(2));
export const save = '078dafd558f6a3cb203dda341bfe28bf1b0329c6b2d175c5ab5d6afe8a9c9171';

export function checkSave(bytes) {
  assert.equal(createHash('sha256').update(Uint8Array.from(bytes)).digest('hex'), save);
}

/** Each start creates a new world. The second opens the first world's midpoint save. */
export async function histories(start, presented = () => {}) {
  let midpoint, endpoint;
  const pin = async (game, tick, hash) => {
    const state = await game.state();
    assert.deepEqual([Number(state.tick), state.hash], [tick, hash]);
  };
  for (const mode of ['continuous', 'reloaded', 'fresh']) {
    const game = await start();
    try {
      await pin(game, 0, world[0]);
      if (mode === 'continuous') {
        await game.advance(30);
        await pin(game, 30, world[1]);
        midpoint = await game.save();
        await game.advance(30);
      } else if (mode === 'reloaded') {
        await game.load(midpoint);
        await pin(game, 30, world[1]);
        await game.advance(30);
      } else {
        await game.advance(60);
      }
      await pin(game, 60, world[2]);
      const bytes = await game.save();
      checkSave(bytes);
      if (endpoint) assert.deepEqual(bytes, endpoint);
      endpoint = bytes;
      await presented(game, mode);
    } finally {
      await game.close();
    }
  }
  return endpoint;
}
