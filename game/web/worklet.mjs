// The mixer on the audio thread (LLP 1183 D10): one processor, on the live clock or
// the held one, that instantiates the mixer module and fills each render quantum
// from it. Batches arrive on a port the game's worker posts to, in order, each once.
class Mixer extends AudioWorkletProcessor {
  constructor({ processorOptions: o }) {
    super();
    this.m = new WebAssembly.Instance(o.module, {}).exports;
    this.p = this.m.player_new(o.rate, o.hz, o.delay, o.held ? 1 : 0);
    // One view of the module's memory, made again only when it grows; and the refusal's receipt, reserved here
    // (the audio crate's `RECEIPT` bytes) and transferred once.
    this.bits = 0; this.view = null; this.memory = null; this.told = false; this.receipt = new Uint8Array(256);
    this.write(o.sounds); this.status(this.m.player_open(this.p));
    this.port.onmessage = ({ data }) => {
      if (data.port) data.port.onmessage = ({ data }) => this.batch(data);
      if ('hidden' in data) this.pause(2, data.hidden);
      if ('volume' in data) this.m.player_volume(this.p, data.volume);
      if ('held' in data) this.m.player_clock(this.p, data.held ? 1 : 0);
      if ('count' in data) this.port.postMessage({ count: data.count, values: this.counts() });
    };
  }
  bytes() { if (this.memory?.buffer !== this.m.memory.buffer) this.memory = new Uint8Array(this.m.memory.buffer); return this.memory; }
  write(bytes) {
    const at = this.m.player_input(this.p, bytes.length);
    this.bytes().set(bytes, at);
  }
  pause(bit, on) { this.bits = on ? this.bits | bit : this.bits & ~bit; this.m.player_pause(this.p, this.bits); }
  batch({ end, paused, bytes }) {
    this.pause(1, paused);
    this.write(bytes); this.status(this.m.player_push(this.p, BigInt(end)));
  }
  // A refusal is reported once, with the audio crate's sentence; the player is silent after it.
  status(code) {
    if (code === 0 || this.told) return;
    this.told = true;
    // The audio thread has no TextDecoder: the page decodes the sentence.
    const at = this.m.player_message(this.p), n = this.m.player_message_len(this.p);
    this.receipt.set(this.bytes().subarray(at, at + n));
    this.port.postMessage({ refused: this.receipt, length: n }, [this.receipt.buffer]);
  }
  counts() {
    const read = i => this.m.player_count(this.p, i);
    const at = this.m.player_keys(this.p), w = new BigUint64Array(this.m.memory.buffer, at, this.m.player_keys_len(this.p));
    const keys = Array.from({ length: w.length / 5 }, (_, i) => w.slice(5 * i, 5 * i + 5).join(':'));
    return { values: Array.from({ length: 34 }, (_, i) => String(read(i))), keys, frame: currentFrame };
  }
  process(_, [[left, right]]) {
    const n = left.length, at = this.m.player_render(this.p, n);
    if (this.view?.buffer !== this.m.memory.buffer || this.at !== at) { this.view = new Float32Array(this.m.memory.buffer, at, 2 * n); this.at = at; }
    const f = this.view;
    for (let i = 0; i < n; i++) { left[i] = f[i]; right[i] = f[n + i]; }
    if (!this.told && this.m.player_count(this.p, 13) > 0n) this.status(1);
    return true;
  }
}
registerProcessor('exact-mixer', Mixer);
