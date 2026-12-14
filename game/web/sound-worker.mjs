// The worker's part of sound (LLP 1183.000 F2), fetched only by a game that registers it:
// it runs beside the session and posts each tick's batch to the audio thread.

export function worker(wasm, session, hz) {
  const sound = wasm.sound_new(session);
  let port, paused = 0;
  const bytes = () => new Uint8Array(wasm.memory.buffer, wasm.sound_output(sound), wasm.sound_output_len(sound)).slice();
  const count = i => wasm.sound_count(sound, i);
  // Until the page links its output, the session keeps what is delivered (64 deliveries), for the first take after.
  // A refusal is the session's, in its message, as `invoke` reads one.
  const take = () => {
    if (!port) return;
    if (wasm.sound_take(sound, session) !== 0) throw Object.assign(Error(''), { bytes: new Uint8Array(wasm.memory.buffer, wasm.message(session), wasm.message_len(session)).slice() });
    const out = bytes(); paused = Number(count(3));
    if (out.length) port.postMessage({ end: Number(wasm.next_tick(session)), paused, bytes: out }, [out.buffer]);
  };
  return {
    take,
    message(value) {
      if (value.sounds) { wasm.sound_sounds(sound); return { sounds: bytes(), hz }; }
      if (value.port) port = value.port;
      if (value.open) { wasm.sound_open(sound, value.open); take(); }
      if (value.close) { wasm.sound_close(sound); port = undefined; }
      // Test sound seam.
    },
  };
}
