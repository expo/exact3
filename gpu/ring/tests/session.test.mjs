import { assertBunVersion } from '../../../game/web/bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { uploadChecks } from './session-uploads.mjs';
import { testSource } from './access.mjs';
import { encodeFrame } from './frame-codec.mjs';
import { decodeReplies } from '../../web/shared/replies.mjs';

globalThis.GPUTextureUsage = { COPY_SRC: 1, COPY_DST: 2, TEXTURE_BINDING: 4, RENDER_ATTACHMENT: 16 };
let source = await readFile(new URL('../ring.mjs', import.meta.url), 'utf8');
const seeds = {
  warmBlocks: ['warmPipelines(this.#raw,hints,this.#held)', 'warmPipelines(this.#raw,hints,false)', 'warmup'],
  warmLoss: ['this.#warm?.close();this.#warm=null;', '', 'warmLoss'],
  warmUnlimited: ['while(!closed&&!held&&active<2', 'while(!closed&&!held', 'warmup'],
  warmDuplicate: ['this.take(id,desc)??', '', 'warmup'],
  warmClosed: ['if(closed)throw error;', '', 'warmTeardown'],
  warmScopes: ['return retryPipeline(raw,desc);', 'return raw.createRenderPipelineAsync(desc);', 'warmup'],
  warmError: ['if(error)throw error;', '', 'warmRefusal'],
  warmStale: ['JSON.stringify(prior)!==JSON.stringify(desc)', 'false', 'warmup'],
  optionalScopes: ['this.#raw.popErrorScope().then(checked,()=>checked(true));', 'this.#track(this.#raw.popErrorScope().then(checked,()=>checked(true)));'],
  uploadLoss: ['this.#tasks.clear();this.#available.length=0;', ''],
  uploadScopeRefusal: ['this.#tasks.add(promise);', 'if(!work)this.#tasks.add(promise);'],
  remapLate: ['slot.buffer.mapAsync(2).then(slot.ready,slot.failed);', 'this.#track(slot.buffer.mapAsync(2).then(slot.ready,slot.failed));'],
  heldUploads: ['if(this.#held)buffer.unmap();', 'if(false)buffer.unmap();'],
  submissionReaders: ['if(work)work.readers++;', 'if(work){work.readers=0;this.#recycle(work);}'],
  privacy: ['#staged', 'staged'],
  publish: ['      if(work.resume)work.resume(work.frame.bytes,work.id,work);', '      for(const [kind,entries] of work.objects)for(const [index,entry] of entries)this.#insert(this.#objects,kind,index,entry);\n      if(work.resume)work.resume(work.frame.bytes,work.id,work);'],
  surfaces: ['if(this.#staged||this.#waiting.length)throw', 'if(false)throw'],
  recoveryFree: ['this.#live();if(this.#recovery!==attempt)', 'if(false)'],
  recoveryOverlap: ['if(this.#recovery)throw', 'if(false)throw'],
  resize: ['!Number.isInteger(width)||!Number.isInteger(height)||width<=0||height<=0', '!width||!height'],
  pending: ['||this.#replies.length', ''],
  destroy: ['entry.value?.destroy?.();entry.value=null', 'entry.value=null'],
  transient: ['globalThis.GPUTextureUsage', '{...globalThis.GPUTextureUsage,TRANSIENT_ATTACHMENT:32}'],
  transientMapping: ['usage:textureUsage(d.usage,globalThis.GPUTextureUsage)', 'usage:textureUsage(d.usage,globalThis.GPUTextureUsage)&~32', 'transient'],
  abandon: ['abandon();throw e;', 'throw e;', 'publish'],
  appliedWrites: ['work.written=(work.written??0)+bytes.length', 'work.written=0', 'publish'],
  // A reaction to the device's loss a call; a drain that waits on queued frames; a frame that does not wait for its
  // pipelines; a pipeline published as it is made; a pipeline refused as its device is lost refused as its descriptor.
  subscriptions: ['for(const p of [this.#staged?.checked,...this.#tasks])', 'for(const p of [this.#staged?.checked,...this.#tasks,this.#loss])'],
  queued: ['||!this.#staged&&!this.#tasks.size', ''],
  pipelineJoin: ['scopes.push(value.then(made=>', '(value.then(made=>', 'pipelines'],
  pipelinePublish: ['entry.value=made;return null;', "entry.value=made;this.#insert(this.#objects,'RenderPipeline',c.handle.index,entry);this.#reply(0n,{name:'PipelineReady',handle:{index:c.handle.index,generation:entry.generation}});return null;", 'pipelines'],
  pipelineLoss: ['e=>answered().then(', 'e=>Promise.resolve().then(', 'pipelines'],
  // A rejected pipeline's wait a reaction to the loss each time.
  rejections: ['e=>answered().then(', 'e=>Promise.race([raw.lost,raw.queue.onSubmittedWorkDone()]).then('],
};
if (process.argv.includes('--seeds')) {
  const refusals = [];
  for (const name of Object.keys(seeds)) {
    const p = Bun.spawn([process.execPath, import.meta.path, '--seed', name], { stdout: 'pipe', stderr: 'pipe' });
    const [out, err, code] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited]);
    assert.equal(code, 1, `${name} must fail`); assert.equal(err, '', 'seed must fail an assertion');
    const check=seeds[name][2]??name,result = JSON.parse(out); assert(result.some(r => r.name === check && r.status === 'FAIL'));
    refusals.push({seed:name,...result.find(r => r.name === check)});
  }
  console.log(JSON.stringify({ refused: refusals }, null, 2)); process.exit(0);
}
const seed = process.argv.includes('--seed') ? process.argv.at(-1) : '';
if (seed) { const [from, to] = seeds[seed]; assert(source.includes(from)); source = source.replaceAll(from, to); }
// The generated modules go to the workspace's build directory: a blocking check must not
// write beneath `gpu/ring`, whose ignored files are part of what the gate hashes.
const built = new URL('../../target/ring-tests/', import.meta.url);
await mkdir(built, { recursive: true });
await writeFile(new URL('session-test.mjs', built), testSource(source).replaceAll("from './", "from '../../ring/"));
await writeFile(new URL('session-release.mjs', built), source.replaceAll("from './", "from '../../ring/"));
const { RingDevice: ReleaseDevice } = await import(new URL('session-release.mjs', built).href);
const { RingDevice, testAccess } = await import(new URL('session-test.mjs', built).href);
const deferred = () => { let resolve; const promise = new Promise(r => resolve = r); return { promise, resolve }; };
// The device's loss, counting each reaction added to it, or to what derives from it, while it is pending.
const counting = state => class extends Promise { then(...a) { state.reactions++; return super.then(...a); } };
// `notice: 'task'` gives a destroyed device's loss a task later, as a browser does; a pipeline answers when the check says.
function gpu({ notice = 'now' } = {}) {
  const loss = deferred(), objects = [], calls = [], pipelines = [], state = { live: 1, ends: 0, submits: 0, writes: 0, reactions: 0, set: [] };
  const raw = {
    lost: new (counting(state))(resolve => loss.promise.then(resolve)), limits: { maxTextureDimension2D: 8192, maxBufferSize: 1e7 }, features: new Set(),
    destroy() { if (state.live) { state.live = 0; if (notice === 'task') setTimeout(loss.resolve); else loss.resolve(); } },
    pushErrorScope(kind) { (state.scopes ??= []).push(kind); },
    async popErrorScope() { state.scopes.pop(); return state.scopeError ?? null; },
    createBuffer: desc => object(desc), createTexture: desc => object(desc),
    createShaderModule: desc => object(desc), createPipelineLayout: desc => object(desc), createRenderPipeline: desc => object(desc),
    createRenderPipelineAsync(desc) { const made = object(desc); return new Promise((resolve, reject) => pipelines.push({ scopes: [...(state.scopes ?? [])], made, resolve: () => resolve(made), reject })); },
    createCommandEncoder() { return { beginRenderPass() { return { draw(n) { if (n < 0) throw TypeError('draw count'); }, setPipeline(p) { state.set.push(p); }, end() { state.ends++; } }; }, finish() { return {}; } }; },
    queue: { writeBuffer() { state.writes++; }, submit() { state.submits++; }, onSubmittedWorkDone: () => new Promise(resolve => setTimeout(resolve)) },
  };
  function object(desc) { const o = { desc, size: desc.size, destroyed: false, destroy() { this.destroyed = true; }, createView() { return {}; } }; objects.push(o); calls.push(desc); return o; }
  return { raw, objects, calls, pipelines, state };
}
async function pendingPrediction() {
  const g = gpu(), d = new RingDevice(g.raw);
  d.submit_bytes(1n, shade(shadingCommands.slice(0, 2)));
  await settle(d);
  const frame = shade(shadingCommands.slice(2, 3));
  d.prewarm(frame);
  await new Promise(resolve => setTimeout(resolve, 5));
  d.submit_bytes(2n, frame);
  await turns();
  assert.equal(g.pipelines.length, 1);
  return { g, d };
}
const handle = index => ({ index, generation: 1 });
const texture = { name: 'CreateTexture', handle: handle(1), desc: { size: { width: 4, height: 4 }, format: { name: 'Rgba8Unorm' }, usage: 8, samples: { name: 'One' } } };
const view = { name: 'CreateTextureView', handle: handle(2), texture: handle(1) };
const begin = { name: 'BeginRenderPass', desc: { colors: [{ view: handle(2), resolve: null, load: { name: 'Load' }, store: { name: 'Store' } }], depth: null, reads: [], pass: 1 } };
function token(d, commands, bytes = new Uint8Array()) {
  const t = Object.freeze({}); testAccess(d).encoded.set(t, { bytes: encodeFrame({ commands, bytes }), arenaLength: bytes.length, staging: commands.some(c => c.name.startsWith('Create')) }); return t;
}
async function drain(d) { const out = []; for (let i = 0; i < 30; i++) { await Promise.resolve(); out.push(...decodeReplies(d.poll())); if (!d.pending()) return out; } throw Error('drain did not rest'); }
// The worker's drain: poll, and while work is pending await `settled()`; a drain that does not rest is refused.
async function settle(d) {
  const out = [];
  for (let turns = 0; d.pending(); turns++) {
    if (turns > 64) throw Error('drain did not rest');
    out.push(...decodeReplies(d.poll())); if (d.pending()) await d.settled();
  }
  return out;
}
const turns = async (n = 16) => { for (let i = 0; i < n; i++) await Promise.resolve(); };
// A frame that makes a shader, a layout and two pipelines; one that draws with the first, which waits for it.
const shadingCommands = [
  { name: 'CreateShaderModule', handle: handle(10), source: { offset: 0, length: 6 }, requires: 0 },
  { name: 'CreatePipelineLayout', handle: handle(11), groups: [] },
  ...[12, 13].map(index => ({ name: 'CreateRenderPipeline', handle: handle(index), desc: { layout: handle(11), shader: handle(10), vertex_entry: { offset: 7, length: 1 }, fragment_entry: null,
    vertices: [], targets: [], depth: null, topology: { name: 'TriangleList' }, strip_index: null, samples: { name: 'One' }, cull: { name: 'None' }, front: { name: 'Ccw' } } })),
];
const shade = (commands, source = 'shader v') => encodeFrame({ commands, bytes: new TextEncoder().encode(source) });
const shading = shade(shadingCommands);
const drawing = encodeFrame({ commands: [texture, view, begin, { name: 'SetPipeline', handle: handle(12) }, { name: 'Draw', vertices: { start: 0, end: 3 }, instances: { start: 0, end: 1 } }, { name: 'EndRenderPass' }], bytes: new Uint8Array() });
const named = (replies, id) => replies.filter(r => r.submission === id).map(r => r.body.name);
const reasons = replies => replies.map(r => r.body.reason ?? r.body.refusal?.reason ?? '');
const canvas = () => ({ width: 4, height: 4, getContext: () => ({ configure() {}, unconfigure() {} }) });
const checks = {
  ...uploadChecks({ RingDevice, testAccess }),
  async warmup() {
    const g = gpu(), d = new RingDevice(g.raw);
    const next = () => new Promise(resolve => setTimeout(resolve, 5));
    const [shader, layout, a, b] = shadingCommands;
    const c = { ...a, handle: handle(14) };
    d.submit_bytes(1n, shade([shader, layout]));
    await settle(d);
    d.hold(true);
    d.prewarm(shade([a, b, c]));
    await next();
    assert.equal(g.pipelines.length, 0, 'hold delays speculative work');
    d.hold(false);
    await next();
    assert.equal(g.pipelines.length, 2, 'bounded speculative jobs');
    assert(!d.pending(), 'no speculative reply or drain dependency');
    d.submit_bytes(2n, shade([]));
    assert.deepEqual(named(await settle(d), 2n), ['Committed']);
    g.pipelines[0].resolve();
    await next();
    assert.equal(g.pipelines.length, 3);
    assert.deepEqual(decodeReplies(d.poll()), [], 'no speculative publication');
    d.submit_bytes(3n, shade([a, b]));
    await turns();
    assert.equal(g.pipelines.length, 3, 'reuse a ready and a pending pipeline');
    assert.deepEqual(decodeReplies(d.poll()), []);
    g.pipelines[1].reject(Error('speculation failed'));
    await turns();
    assert.equal(g.pipelines.length, 4, 'retry the real request');
    assert.deepEqual(g.pipelines[3].scopes, ['out-of-memory', 'internal', 'validation']);
    assert.deepEqual(g.state.scopes, []);
    g.pipelines[3].resolve();
    assert.deepEqual(named(await settle(d), 3n), ['PipelineReady', 'PipelineReady', 'Committed']);
    g.pipelines[2].resolve();
    await turns();
    d.submit_bytes(4n, shade([c], 'shader w'));
    await turns();
    assert.equal(g.pipelines.length, 5, 'a different entry cannot reuse a prediction');
    g.pipelines[4].resolve();
    await settle(d);
    d.free();
  },
  async warmTeardown() {
    for (const free of [false, true]) {
      const { g, d } = await pendingPrediction();
      if (free) d.free(); else g.raw.destroy();
      await turns();
      g.pipelines[0].reject(Error('late prediction'));
      await turns();
      assert.equal(g.pipelines.length, 1, 'closed device cannot retry');
      if (!free) {
        assert.deepEqual(decodeReplies(d.poll()).map(r => r.body.name), ['Refused', 'DeviceLost']);
        d.free();
      }
    }
  },
  async warmRefusal() {
    const { g, d } = await pendingPrediction();
    g.state.scopeError = Error('retry scope rejected');
    g.pipelines[0].reject(Error('prediction failed'));
    await turns();
    g.pipelines[1].resolve();
    const replies = await settle(d);
    assert.deepEqual(named(replies, 2n), ['Refused']);
    assert.match(replies[0].body.refusal.reason, /retry scope rejected/);
    d.free();
  },
  async warmLoss() {
    const g = gpu(), d = new RingDevice(g.raw);
    d.submit_bytes(1n, shade(shadingCommands.slice(0, 2)));
    await settle(d);
    d.prewarm(shade(shadingCommands.slice(2)));
    await new Promise(resolve => setTimeout(resolve, 5));
    g.raw.destroy();
    await turns();
    assert.equal(testAccess(d).warm, null);
    for (const pipeline of g.pipelines) pipeline.resolve();
    await turns();
    assert.deepEqual(decodeReplies(d.poll()).map(r => r.body.name), ['DeviceLost']);
    d.free();
  },
  async privacy() {
    const g = gpu(), d = new ReleaseDevice(g.raw);
    const allowed = ['constructor', 'encode_fixture', 'submit_encoded', 'submit_bytes', 'submit', 'generation', 'capabilities', 'adapter', 'lost', 'pending', 'settled', 'poll', 'attach', 'resize', 'detach', 'recover', 'hold', 'prewarm', 'free'].sort();
    assert.deepEqual([...Reflect.ownKeys(d), ...Reflect.ownKeys(Object.getPrototypeOf(d))].sort(), allowed, 'session public surface');
    assert(!/testAccess|mutate_encoded/.test(source), 'release has no test access'); d.free();
  },
  // A steady page's drains add nothing that outlives them to the device's loss.
  async subscriptions() {
    const read = async frames => {
      const g = gpu(), d = new RingDevice(g.raw);
      for (let i = 1; i <= frames; i++) { d.submit_encoded(BigInt(i), token(d, [])); await settle(d); }
      const outstanding = { reactions: g.state.reactions, waiters: testAccess(d).waiters?.size ?? 0 }; d.free(); return outstanding;
    };
    const [small, large] = [await read(64), await read(512)];
    assert.deepEqual(large, small, `the loss's subscriptions after 512 drained frames are those after 64: ${JSON.stringify({ small, large })}`);
    assert(small.reactions <= 2 && small.waiters === 0, `a steady page keeps one loss handler: ${JSON.stringify(small)}`);
  },
  // A pipeline refused on a live device waits for the queue's answer through the device's one loss handler, and nothing of
  // the wait outlives it, however many attempts are refused.
  async rejections() {
    const read = async attempts => {
      const g = gpu(), d = new RingDevice(g.raw);
      for (let i = 1; i <= attempts; i++) {
        d.submit_bytes(BigInt(i), shading); await turns();
        for (const p of g.pipelines.splice(0)) p.reject(Error('entry point absent'));
        assert.deepEqual(named(await settle(d), BigInt(i)), ['Refused'], 'each attempt is refused');
      }
      const outstanding = { reactions: g.state.reactions, waiters: testAccess(d).waiters.size }; d.free(); return outstanding;
    };
    const [small, large] = [await read(64), await read(512)];
    assert.deepEqual(large, small, `the loss's subscriptions after 512 refused pipeline attempts are those after 64: ${JSON.stringify({ small, large })}`);
    assert(small.reactions <= 2 && small.waiters === 0, `refused pipelines keep one loss handler: ${JSON.stringify(small)}`);
  },
  // Work only queued (nothing staged, no task tracked, no loss) is what the next poll starts: `settled` resolves at once.
  async queued() {
    const g = gpu(), d = new RingDevice(g.raw);
    d.submit_encoded(1n, token(d, [])); await settle(d);
    testAccess(d).waiting.push({ id: 2n, bytes: encodeFrame({ commands: [], bytes: new Uint8Array() }), encoded: null, objects: new Map(), readers: 0 });
    const first = await Promise.race([d.settled().then(() => 'settled'), turns().then(() => 'waiting')]);
    assert.equal(first, 'settled', 'settled resolves at once when frames only wait');
    assert.deepEqual(named(await settle(d), 2n), ['Committed'], 'and the drain then commits the waiting frame'); d.free();
  },
  // A pipeline compiles beside its frame: nothing of the frame, or of a frame that waits on it, is written or published
  // before every pipeline answers; a refusal unpublishes the frame and frees its handles; a loss is a loss.
  async pipelines() {
    const opened = (options) => { const g = gpu(options), d = new RingDevice(g.raw); d.submit_bytes(1n, shading); d.submit_bytes(2n, drawing); return { g, d }; };
    let { g, d } = opened();
    await turns(); assert.equal(g.pipelines.length, 2, 'both pipelines are asked for at once');
    assert.deepEqual(decodeReplies(d.poll()), [], 'nothing replies while the pipelines compile, the error scopes answered');
    g.pipelines[0].resolve(); await turns();
    assert.deepEqual(decodeReplies(d.poll()), [], 'one pipeline made publishes nothing while the other compiles');
    assert.deepEqual([g.state.set.length, g.state.ends, g.state.writes, g.state.submits], [0, 0, 0, 0], 'the frame that draws with it waits');
    g.pipelines[1].resolve(); let replies = await settle(d);
    assert.deepEqual(named(replies, 1n), ['PipelineReady', 'PipelineReady', 'Committed'], 'the pipelines are published with their frame');
    assert(named(replies, 2n).includes('Committed'), 'and the frame that waited draws');
    assert.equal(g.state.set[0], g.pipelines[0].made, 'with the pipeline made'); d.free();
    // Refused on a live device: the frame is refused at the pipeline, nothing of it published, and its handles taken again.
    ({ g, d } = opened()); await turns();
    g.pipelines[0].resolve(); g.pipelines[1].reject(Error('entry point absent')); replies = await settle(d);
    const refused = replies.find(r => r.submission === 1n);
    assert.equal(refused?.body.name, 'Refused', 'a refused pipeline refuses its frame');
    assert.equal(refused.body.refusal.command_index, 3); assert.match(refused.body.refusal.reason, /^WebGPU validation: entry point absent; fix: /);
    assert(!named(replies, 1n).includes('PipelineReady') && !named(replies, 2n).includes('Committed') && g.state.set.length === 0, 'nothing of it is published or drawn');
    assert(g.pipelines[0].made.destroyed, 'the pipeline made beside it is destroyed');
    d.submit_bytes(3n, shading); await turns(); g.pipelines[2].resolve(); g.pipelines[3].resolve();
    assert.deepEqual(named(await settle(d), 3n), ['PipelineReady', 'PipelineReady', 'Committed'], 'its handles are taken again'); d.free();
    // Refused as the device is lost, before the device's notice: the loss, not a refusal of the descriptor.
    ({ g, d } = opened({ notice: 'task' })); await turns();
    g.raw.destroy(); g.pipelines[0].reject(Error('device lost')); g.pipelines[1].reject(Error('device lost')); replies = await settle(d);
    assert(named(replies, 0n).includes('DeviceLost'), 'the loss is replied');
    assert(!reasons(replies).some(r => /WebGPU validation/.test(r)), `a pipeline refused as its device is lost is the loss: ${reasons(replies).join(' | ')}`);
    assert(reasons(replies.filter(r => r.submission === 1n)).every(r => /device lost before commit/.test(r)), 'its frame is refused as lost'); d.free();
    // Made after the loss: nothing published.
    ({ g, d } = opened()); await turns();
    g.raw.destroy(); g.pipelines[0].resolve(); g.pipelines[1].resolve(); replies = await settle(d);
    assert(named(replies, 0n).includes('DeviceLost') && !replies.some(r => ['PipelineReady', 'Committed'].includes(r.body.name)), 'a pipeline made after its device was lost publishes nothing'); d.free();
  },
  async publish() {
    const g = gpu(), d = new RingDevice(g.raw);
    const commands = [texture, view, {name:'CreateBuffer',handle:handle(3),desc:{size:4n,usage:2}}, {name:'WriteBuffer',buffer:handle(3),offset:0n,bytes:{offset:0,length:4}}, begin, { name: 'Draw', vertices: { start: 1, end: 0 }, instances: { start: 0, end: 1 } }, { name: 'EndRenderPass' }];
    d.submit_encoded(1n, token(d, commands,new Uint8Array(4))); const failed = await drain(d);
    assert(failed.some(r => r.body.name === 'Fault'), 'deferred draw must fault');
    assert(failed.some(r=>r.body.reason?.includes('applied 4 write bytes and 0 command buffers')), 'fault counts applied writes');
    assert(g.objects.every(o => o.destroyed), 'fault destroys unpublished objects');
    d.submit_encoded(2n, token(d, [texture, view]));
    assert((await drain(d)).some(r => r.body.name === 'Committed'), 'repair reuses failed handles');
    assert.equal(g.state.ends, 1, 'fault ends open pass'); assert.equal(g.state.submits, 0, 'fault drops encoder'); d.free();
  },
  async surfaces() {
    for (const edit of ['attach', 'resize', 'detach']) {
      const g = gpu(), d = new RingDevice(g.raw), c = canvas(); await d.attach(0, c);
      d.submit_encoded(1n, token(d, [texture, view])); d.submit_encoded(2n, token(d, []));
      await assert.rejects(async () => edit === 'attach' ? d.attach(1, canvas()) : edit === 'resize' ? d.resize(0, 8, 8) : d.detach(0), /surface busy.*fix: poll/);
      assert.equal(c.width, 4); assert.equal(c.height, 4); await drain(d); d.free();
    }
  },
  async recoveryFree() {
    const old = gpu(), next = gpu(), request = deferred(), d = new RingDevice(old.raw, { request: () => request.promise });
    old.raw.destroy(); await d.lost(); const recovery = d.recover(); d.free(); request.resolve(next.raw);
    await assert.rejects(recovery, /released|cancelled/); assert.equal(old.state.live + next.state.live, 0, 'abandoned device destroyed');
  },
  async recoveryOverlap() {
    const old = gpu(), next = gpu(), request = deferred(); let requests = 0;
    const d = new RingDevice(old.raw, { request: () => { requests++; return request.promise; } }); old.raw.destroy(); await d.lost();
    const first = d.recover(), second = d.recover(); first.catch(() => {}); request.resolve(next.raw);
    await assert.rejects(second, /recovery.*pending/); await first;
    assert.equal(requests, 1); assert.equal(d.generation(), 2); assert.equal(next.state.live, 1); d.free(); assert.equal(next.state.live, 0);
  },
  async resize() {
    const g = gpu(), d = new RingDevice(g.raw), c = canvas(); await d.attach(0, c);
    for (const bad of [0, -1, 0.5, NaN, Infinity, 8193]) for (const [w, h] of [[bad, 8], [8, bad]]) {
      await assert.rejects(d.resize(0, w, h), /dimensions/); assert.deepEqual([c.width, c.height], [4, 4], 'invalid resize changes neither dimension');
    }
    await d.resize(0, 8, 16); assert.deepEqual([c.width, c.height], [8, 16]); d.free();
  },
  async pending() {
    const g = gpu(), d = new RingDevice(g.raw); d.submit_encoded(1n, {});
    assert(d.pending(), 'pending includes immediate refusal'); assert.equal(decodeReplies(d.poll())[0].body.name, 'Refused'); assert(!d.pending());
    d.submit_encoded(2n, token(d, [])); await Promise.resolve(); await Promise.resolve();
    assert(d.pending(), 'pending includes completed asynchronous reply'); await drain(d); d.free();
  },
  async destroy() {
    const g = gpu(), d = new RingDevice(g.raw);
    d.submit_bytes(1n, encodeFrame({ commands: [texture, { name: 'CreateBuffer', handle: handle(3), desc: { size: 4n, usage: 2 } }], bytes: new Uint8Array() })); await drain(d);
    d.submit_bytes(2n, encodeFrame({ commands: [{ name: 'Destroy', kind: { name: 'Texture' }, handle: handle(1) }, { name: 'Destroy', kind: { name: 'Buffer' }, handle: handle(3) }], bytes: new Uint8Array() })); await drain(d);
    assert(g.objects.every(o => o.destroyed), 'Destroy releases GPU allocation'); d.free();
  },
  async transient() {
    const g = gpu(), d = new RingDevice(g.raw), t = structuredClone(texture); t.desc.usage = 24;
    d.submit_bytes(1n, encodeFrame({ commands: [t], bytes: new Uint8Array() })); const replies = await drain(d);
    assert(replies.some(r => r.body.name === 'Refused' && /TransientAttachments/.test(r.body.refusal.reason)), 'unsupported transient capability refused');
    assert.equal(g.objects.length, 0); d.free();
    globalThis.GPUTextureUsage.TRANSIENT_ATTACHMENT = 32;
    try {
      const supported = gpu(), device = new RingDevice(supported.raw);
      device.submit_bytes(1n, encodeFrame({ commands: [t], bytes: new Uint8Array() }));
      assert((await drain(device)).some(r => r.body.name === 'Committed'));
      assert.equal(supported.calls[0].usage, 48, 'transient bit reaches browser'); device.free();
    } finally { delete globalThis.GPUTextureUsage.TRANSIENT_ATTACHMENT; }
  },
};
const results = [];
for (const [name, check] of Object.entries(checks)) {
  try { await check(); results.push({ name, status: 'PASS' }); }
  catch (e) { results.push({ name, status: 'FAIL', reason: e.message }); process.exitCode = 1; }
}
console.log(JSON.stringify(results, null, 2));
