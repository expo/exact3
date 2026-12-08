import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { describe, test } from 'bun:test';
import { withoutGate, soundGate } from '../build.mjs';
import { poll } from '../gamepad.mjs';

describe('compile-time gated Web Gamepad support (LLP 1226.002 D3)', () => {
  test('GAMEPAD=false deletes every gamepad reference cleanly (0 B when unused)', async () => {
    const host = await readFile(new URL('../host.mjs', import.meta.url), 'utf8');
    const stripped = withoutGate(host, 'GAMEPAD');
    assert(!stripped.includes('gamepad.mjs'), 'GAMEPAD=false must remove gamepad.mjs import');
    assert(!stripped.includes('GAMEPAD'), 'GAMEPAD=false must leave zero GAMEPAD identifiers');
    const gated = soundGate(host, false, false, false, false, false);
    assert(gated.includes('GAMEPAD = false'));
  });

  test('poll emits PadJoin, PadButton, PadAxis deltas, and PadLeave on disconnect', () => {
    const sent = [];
    const abort = new AbortController();
    let pads = [{
      index: 0,
      connected: true,
      buttons: [{ pressed: true }, { pressed: false }],
      axes: [0.75, -0.5, 0, 0],
    }];
    const env = {
      navigator: { getGamepads: () => pads },
      addEventListener() {},
    };
    const handle = poll(e => sent.push(e), abort.signal, env);
    assert.deepEqual(sent, [
      { name: 'PadJoin', 0: 0 },
      { name: 'PadButton', 0: 0, 1: 0, 2: true },
      { name: 'PadAxis', 0: 0, 1: 0, 2: 0.75 },
      { name: 'PadAxis', 0: 0, 1: 1, 2: -0.5 },
    ]);

    // Unchanged state sends nothing.
    sent.length = 0;
    handle.step();
    assert.deepEqual(sent, []);

    // Disconnect emits PadLeave.
    pads = [];
    handle.step();
    assert.deepEqual(sent, [{ name: 'PadLeave', 0: 0 }]);
    abort.abort();
  });
});
