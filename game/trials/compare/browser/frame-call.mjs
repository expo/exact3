import assert from 'node:assert/strict';

// The ring's one call into the encoder for a frame, as its source writes it.
const CALL = 'if(frame(pointer,view,phase)!==0)';

/** The ring's source with that call timed alone, before the ring acts on its answer: `globalThis.frameMicros` after each frame. */
export function timedFrame(ring) {
  assert.equal(ring.split(CALL).length, 2, `the ring calls the encoder for a frame once, as \`${CALL}\`; fix: write the call as gpu/ring/ring.mjs now has it in game/trials/compare/browser/frame-call.mjs`);
  return ring.replace(CALL, 'const t=performance.now(),frameStatus=frame(pointer,view,phase);globalThis.frameMicros=(performance.now()-t)*1000;if(frameStatus!==0)');
}
