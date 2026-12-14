import { parseAst } from 'rolldown/parseAst';
// The game's HTML may call open() without reading the check page's query.
const checkHost = host => host.replace('workerOptions.origin = performance.timeOrigin;', `$&
  const probeQuery = new URLSearchParams(location.search);
  if (probeQuery.has('wasm')) workerOptions.wasm = probeQuery.get('wasm');
  if (probeQuery.has('table')) workerOptions.table = probeQuery.get('table');
  if (probeQuery.has('raw-args')) workerOptions.rawArgs = probeQuery.get('raw-args');`);
const besidePage = worker => worker.replaceAll("'./ring/", "'../ring/").replace("new URL('./looks', import.meta.url)", "new URL('../looks', import.meta.url)")
    .replace("let asked = ask(false), compiled = WebAssembly.compileStreaming(fetch(new URL('./fixture.wasm', import.meta.url), { signal: lifetime.signal }));", "let asked = ask(false), compiled;")
    .replace('asked.catch(() => {}); compiled.catch(() => {});', 'asked.catch(() => {});')
    .replace('const module = await wait(earlyWasm)', "const module = await wait(WebAssembly.compileStreaming(fetch(new URL(options.wasm ? './' + options.wasm : '../fixture.wasm', import.meta.url), { signal: lifetime.signal })))");
// Mutations replace release operations in the check copy, never production hooks.
export function instrument(host, worker, seed, html = '') {
  host = host.replace('// Test control seam.', "sound: () => sound && sound.then(s => s.ready), rollback: value => request('rollback', { value }), stall: n => request('stall', { n }), ran: () => request('ran'), input: kind => request('input', { kind, at: performance.now() }), armResume: () => request('armResume'), firstResumed: async () => { for (;;) { const s = await request('stats'); if (s.firstResumed) return s.firstResumed; await new Promise(r => setTimeout(r, 5)); } }, stats: () => request('stats'), lose: () => request('lose'), measure: () => request('measure'), rate: () => request('rate'), wakeTick: () => request('wakeTick'), growNext: () => request('growNext'), resizeTest: (width, height, ratio) => request('resize', { facts: { width, height, ratio } }), rawInput: bytes => request('rawInput', { bytes }),");
  host = checkHost(host);
  worker = besidePage(worker);
  const args = /const args = (encode\(\{.*?\}, argumentsShape\));/;
  if (!args.test(worker)) throw Error('the worker\'s arguments seam is missing');
  worker = worker.replace(args, "const args = options.rawArgs ? Uint8Array.from(options.rawArgs.split(','), Number) : $1;");
  worker = worker.replace("readSidecar(new URL('./refusals.json', import.meta.url), lifetime.signal)", "readSidecar(new URL(testTable || './refusals.json', import.meta.url), lifetime.signal)")
    .replace('const { canvas, facts, options } = data;', "const { canvas, facts, options } = data; testTable = options.table ?? '';");
  worker = worker.replace('// Test worker seam.', `let testTable = '';
const counts = { ran: [], submits: 0, polls: 0, ticks: 0, callbacks: 0, grows: 0, copies: 0, copied: 0, arena: 0, events: [] };
let testingClock = false, fakeTime = 0, growAfterSubmit = false, captureResume = false;
const clockNow = () => testingClock ? fakeTime : performance.now();
const requestFrame = cb => testingClock ? 0 : requestAnimationFrame(cb);
const nativeAdvance = advance;
`);
  worker = worker.replaceAll('performance.now()', 'clockNow()').replace('fakeTime : clockNow()', 'fakeTime : performance.now()').replaceAll('requestAnimationFrame(now =>', 'requestFrame(now =>');
  // A recording owns a copy for inspection; it is outside the ring's handoff.
  const capture = '(() => { counts.recording = true; try { const frame = recordedFrame(output(), wasm.output_arena_len(pointer)); counts.frame = [...frame]; return frame; } finally { counts.recording = false; } })()';
  worker = worker.replace('recordedFrame(output(), wasm.output_arena_len(pointer))', capture);
  worker = worker.replace('async function live(now) {', 'async function live(now) { counts.callbacks++;');
  worker = worker.replace('if (away || !turned.rest) schedule();', `if (counts.wakeCallbacks?.length < 2) counts.wakeCallbacks.push({ ticks: counts.ticks - counts.wakeStart, time: now });
  if (captureResume === 'next') { counts.firstResumed = state(); held = true; captureResume = false; }
  if (away || !turned.rest) schedule();`);
  worker = worker.replace("case 'suspend':", "case 'suspend': if (captureResume) captureResume = data.value ? 'hidden' : 'next';");
  worker = worker.replace(/(case 'input':[\s\S]*?invoke\('input'\);)/, '$1 if (!held && !counts.wakeCallbacks) { counts.wakeCallbacks = []; counts.wakeStart = counts.ticks; } counts.events.push(data.kind);');
  worker = worker.replace('if (!await drain()) return;', `if (growAfterSubmit) {
    growAfterSubmit = false; const buffer = wasm.memory.buffer;
    wasm.allocate(pointer, buffer.byteLength + 1024 * 1024);
    if (buffer.byteLength === 0) counts.grows++;
  } if (!await drain()) return;`);
  worker = worker.replace("const ran = n => {", "const ran = n => { counts.ticks += n;");
  worker = worker.replace('const binding = bindEncoder', 'const binding = bindEncoder');
  worker = worker.replace('held = options.held ?? false;', `
      const slice = Uint8Array.prototype.slice;
      Uint8Array.prototype.slice = function(...args) {
        const result = slice.apply(this, args);
        if (!counts.recording && this.buffer === wasm.memory.buffer) {
          const end = wasm.output(pointer) + wasm.output_len(pointer) - 8, start = end - wasm.output_arena_len(pointer);
          const first = Math.trunc(Number(args[0]) || 0), from = this.byteOffset + Math.min(this.length, first < 0 ? Math.max(0, this.length + first) : first);
          const bytes = Math.max(0, Math.min(end, from + result.length) - Math.max(start, from));
          if (bytes) { counts.copies++; counts.copied += bytes; }
        }
        return result;
      };
      const submit = submitFrame, poll = device.poll.bind(device);
      submitFrame = (...args) => { counts.submits++; const result = submit(...args); counts.arena = wasm.output_arena_len(pointer); return result; };
      device.poll = (...args) => { counts.polls++; return poll(...args); };
      held = options.held ?? false;`);
  worker = worker.replace('// Test message seam.', `case 'stats': return { ...counts, generation: device.generation() };
    case 'rawInput': put(Uint8Array.from(data.bytes)); invoke('input'); return;
    case 'armResume': captureResume = 'armed'; counts.firstResumed = null; return;
    case 'growNext': growAfterSubmit = true; return;
    case 'wakeTick': {
      // A tick run clears what waits for one: the wake alone must keep the clock awake.
      stopCallback(); testingClock = true; fakeTime = 0; held = false; advance(1); invoke('clock', 1);
      const before = counts.ticks, callbacks = counts.callbacks; wake(); invoke('live', 0);
      for (let i = 1; i <= 2 && callback !== undefined; i++) { callback = undefined; fakeTime = i * 1000 / 120; await live(fakeTime); }
      stopCallback(); held = true; testingClock = false;
      return { ticks: counts.ticks - before, callbacks: counts.callbacks - callbacks };
    }
    case 'rate': {
      stopCallback(); testingClock = true; fakeTime = 0; held = false; invoke('clock', 1); invoke('live', 0);
      const before = counts.ticks, callbacks = counts.callbacks; schedule();
      for (let i = 1; i <= 240; i++) {
        fakeTime = i * 1000 / 120;
        await dispatch({ type: 'input', kind: { name: 'Pointer', 0: { position: [i, i], view_size: [34816, 34816], view: 0, phase: { name: 'Move' }, ray: null } } });
        callback = undefined; await live(fakeTime);
      }
      const ticks = counts.ticks - before, callbacksRun = counts.callbacks - callbacks;
      fakeTime += 3000; callback = undefined; await live(fakeTime);
      const stallTicks = counts.ticks - before - ticks;
      stopCallback(); held = true; testingClock = false;
      return { ticks, callbacks: callbacksRun, stallTicks, cap: state().cap };
    }
    case 'lose': raw.destroy(); await device.lost(); return;
    case 'stall': { const end = Date.now() + data.n; while (Date.now() < end); return; }
    case 'rollback': {
      const call = name => { if (wasm[name](pointer) !== 0) throw Error(name + ' refused; fix: hold a checkpoint of this history first'); };
      if (data.value.checkpoint) call('sound_hold');
      if (data.value.restore) { call('sound_rewind'); advance(0); }
      if (data.value.confirm) { call('sound_confirm'); heard.take(); }
      return heard.message({});
    }
    case 'ran': return counts.ran;
    case 'measure': {
      const blocks = [];
      for (let block = 0; block < 12; block++) {
        let elapsed = 0;
        for (let i = 0; i < 50; i++) {
          const begin = performance.now(); advance(1); submitFrame(++submission, 0, 1);
          elapsed += performance.now() - begin; await drain();
        }
        if (block >= 2) blocks.push(elapsed / 50);
      }
      return { blocks, framesPerBlock: 50, warmup: 100, includes: 'advance + frame + synchronous submit; GPU drain outside timing' };
    }`);
  const replace = (from, to) => { if (!worker.includes(from)) throw Error(`seed source missing: ${seed}`); worker = worker.replace(from, to); };
  if (seed === 'live-capture') replace(capture, '(counts.frame = output().slice())');
  // The clock is the session's: a seed is a worker that ticks or draws by its own reckoning.
  if (seed === 'rest-wake') replace("invoke('live', now);", "advance(1); invoke('live', now);");
  if (seed === 'held-recovery') replace("await arrive(null, held || suspended ? null : () => draw(1, false));", "await arrive(null, () => draw(1, false));");
  if (seed === 'clock-picture') replace('async function draw(phase, inspect = true) {', 'async function draw(phase, inspect = true) { phase = (performance.now() % 1000) / 1000;');
  if (seed === 'input') replace("invoke('input');", '/* dropped admission */');
  if (seed === 'rest') { replace('if (turned.draw) await draw(', 'if (true) await draw('); replace('if (!turned.rest) schedule();', 'schedule();'); }
  if (seed === 'backlog') replace('if (turned.ticks) ran(turned.ticks);', "if (turned.ticks) ran(turned.ticks); if (turned.ticks >= state().cap) advance(Math.floor((now - self.lastLive) * tickRate / 1000) - turned.ticks); self.lastLive = now;");
  if (seed === 'rest-callback') replace('if (!turned.rest) schedule();', 'schedule();');
  if (seed === 'wake') replace("const wake = () => { invoke('clock', 2); schedule(); };", 'const wake = () => schedule();');
  if (seed === 'rate') replace('if (turned.ticks) ran(turned.ticks);', "if (turned.ticks) ran(turned.ticks); else advance(1);");
  if (seed === 'suspended-advance') replace("if (suspended) throw Error('session suspended; fix: resume before advancing');", '');
  if (seed === 'typed-refusal') replace('const found = typed ? decodeRefusal(bytes, rows) :', 'const found = typed ? `E0001: ${rows.E0001.template}` :');
  if (seed === 'panic-message') replace("typeof rows[code].template === 'string' &&", 'false &&');
  if (seed === 'eager-table') replace('async function dispatch(data) {', 'table();\nasync function dispatch(data) {');
  if (seed === 'table-per-refusal') replace('const table = () => refusals ??= readSidecar(', 'const table = () => refusals = readSidecar(');
  if (seed === 'table-failure') replace('return `${code}: the refusal table could not be read; fix: reload the page`;', 'return text;');
  if (seed === 'table-fault') { replace('  try {\n', '  {\n'); replace('  } catch {}\n', '  }\n'); }
  if (seed === 'receipt-twice') replace('(error.described ??= sentence(error.bytes)', '(sentence(error.bytes)');
  if (seed === 'contact-capture') host = host.replace("listen(canvas, 'lostpointercapture', e => cancel(e.pointerId));", '');
  if (seed === 'contact-blur') host = host.replace("listen(canvas, 'blur', release); listen(window, 'blur', release);", '');
  if (seed === 'contact-suspend') host = host.replace('if (value) release();', '');
  if (seed === 'atomic-resize') replace("invoke('resize', 0, width, height, ratio);", "try { invoke('resize', 0, width, height, ratio); } catch { return; }");
  if (seed === 'resize') { const from = 'ratio: Math.min(devicePixelRatio, s.max) * s.factor }'; if (!host.includes(from)) throw Error(`seed source missing: ${seed}`); host = host.replace(from, 'ratio: 1 }'); }
  if (seed === 'loss') replace("invoke('rebuild', device.generation());", '/* missing rebuild */');
  if (seed === 'panic') replace('losses >= 5 || wasm?.panicked(pointer)', 'losses >= 5');
  if (seed === 'save') replace("invoke('load'); if (away)", "/* ignored load */ if (away)");
  // When each tick ran, on the clock every page and worker shares.
  replace('const ran = n => {', 'const ran = n => { counts.ran.push([Number(wasm.next_tick(pointer)), performance.timeOrigin + performance.now()]); if (counts.ran.length > 3000) counts.ran.shift();');
  // The page's sound glue stands behind the build's `SOUND`, here set: a seed removes the whole statement.
  const hostSwap = (from, to) => { if (!from.test(host)) throw Error(`seed source missing: ${seed}`); host = host.replace(from, to); };
  if (seed === 'sound-suspend') hostSwap(/\w+ && sound\?\.then\(s => s\?\.suspend\(value\)\); /, '');
  if (seed === 'sound-close') hostSwap(/SOUND && ending\.push\(gate\.heard\?\.close\(\)\);/, '');
  // Closing waits for sound's module; a module that arrives after closing starts sound; one that does not load is not said;
  // the page's activation before `open` is not read; the gate's listeners outlive its gesture.
  if (seed === 'sound-close-import') hostSwap(/return closing = Promise\.resolve\(\)\.then/, 'return closing = Promise.resolve(sound).then');
  if (seed === 'sound-close-unguarded') hostSwap(/gate\.closed \? null : /, '');
  if (seed === 'sound-console-unheard') hostSwap(/ : console\.error\(reason\)/, ' : undefined');
  if (seed === 'sound-import-unheard') hostSwap(/gate\.closed \|\| report\(/, 'gate.closed || console.debug(');
  if (seed === 'sound-activation-unread') hostSwap(/gestured: !!navigator\.userActivation\?\.hasBeenActive/, 'gestured: false');
  if (seed === 'sound-gate-kept') hostSwap(/serve: \(\) => served\.abort\(\)/, 'serve: () => {}');
  // The messages the instrumented host and worker add to the page's protocol.
  const messages = { stall: { id: 'integer', n: 'integer' }, ran: { id: 'integer' }, rollback: { id: 'integer', value: 'any' }, stats: { id: 'integer' }, lose: { id: 'integer' }, measure: { id: 'integer' }, rate: { id: 'integer' }, wakeTick: { id: 'integer' }, growNext: { id: 'integer' }, armResume: { id: 'integer' }, rawInput: { id: 'integer', bytes: 'bytes' } };
  return { host, worker, html, messages };
}

/** The check page alone asks for counters and copies cue keys from the worker. */
export function soundCheck(sources) {
  const page = sources['./sound.mjs'], worker = sources['./sound-worker.mjs'];
  const mixerSeam = '// Test mixer seam.', workerSeam = '// Test sound seam.';
  if (!page.includes(mixerSeam) || !worker.includes(workerSeam)) throw Error('a sound check seam is missing');
  const counters = `const COUNTS = ['frames', 'ticks', 'starved', 'lateBatches', 'lateCommands', 'held', 'shrunk', 'resyncs', 'skipped', 'starts', 'dropped', 'repeated', 'idle', 'refusals', 'digest', 'next', 'arrived', 'beyond'];
  const asked = new Map(), receive = node.port.onmessage;
  let id = 0;
  node.port.onmessage = event => {
    const { count, values } = event.data;
    if (!count) return receive(event);
    asked.get(count)?.(values);
    asked.delete(count);
  };
  /** What the player counts, read on the audio thread. */
  node.counts = () => new Promise(resolve => {
    asked.set(++id, ({ values, ...rest }) => resolve({ ...Object.fromEntries(COUNTS.map((name, i) => [name, BigInt.asUintN(64, BigInt(values[i]))])), leads: values.slice(COUNTS.length).map(Number), ...rest }));
    node.port.postMessage({ count: id });
  });`;
  const ledger = `if (value.raw) port.postMessage({ end: Number(wasm.next_tick(session)), paused, bytes: Uint8Array.from(value.raw) });
      const words = new BigUint64Array(wasm.memory.buffer, wasm.sound_keys(sound), wasm.sound_keys_len(sound));
      const keys = Array.from({ length: words.length / 5 }, (_, i) => words.slice(5 * i, 5 * i + 5).join(':'));
      return { cues: Number(count(0)), history: Number(count(1)), dropped: Number(count(2)), paused: Number(count(3)), beyond: Number(count(4)), keys };`;
  return {
    'sound.mjs': page.replaceAll("new URL('./", "new URL('../").replace(mixerSeam, counters),
    'sound-worker.mjs': worker.replace(workerSeam, ledger),
  };
}

/** The check worker is one directory deeper than the page assets it fetches. */
export function pictureCheck(source) {
  const checked = source.replaceAll('`./assets/${name}`', '`../assets/${name}`');
  if (checked === source || checked.includes('`./assets/${name}`')) throw Error('picture check did not rebase every asset URL');
  return checked;
}

/** The sounding page's seeded files: what a seed breaks in the worklet or the page's part. */
export function soundSeed(name, source, seed) {
  const swap = (from, to) => { if (!source.includes(from)) throw Error(`seed source missing: ${seed}`); return source.replace(from, to); };
  if (seed === 'sound-hidden' && name === 'sound.mjs') return swap("listen(document, 'visibilitychange', () => { apply().catch(report); });", '');
  if (seed === 'sound-hidden' && name === 'worklet.mjs') return swap("if ('hidden' in data) this.pause(2, data.hidden);", '');
  if (seed === 'sound-master-stale' && name === 'worklet.mjs') return swap("if ('volume' in data)", "if ('volume' in data && !this.bits)");
  if (seed === 'sound-refusal' && name === 'worklet.mjs') return swap('if (code === 0 || this.told) return;', 'return;');
  if (seed === 'sound-swap' && name === 'worklet.mjs') return swap('left[i] = f[i]; right[i] = f[n + i];', 'left[i] = f[n + i]; right[i] = f[i];');
  if (seed === 'sound-offset' && name === 'worklet.mjs') return swap('left[i] = f[i]; right[i] = f[n + i];', 'const j = i ? i - 1 : 0; left[i] = f[j]; right[i] = f[n + j];');
  if (seed === 'sound-hidden-open' && name === 'sound.mjs') return swap('const opening = gestured && linked && told !== linked;', 'const opening = gestured && !document.hidden && linked && told !== linked;');
  // A gesture made before the page's sound exists is lost; a cue taken while no output is linked is dropped; closing waits for the context.
  if (seed === 'sound-gesture-early' && name === 'sound.mjs') return swap('gestured = gate.gestured,', 'gestured = false,');
  if (seed === 'sound-take-closed' && name === 'sound-worker.mjs') return swap('    if (!port) return;\n', '    if (!port) { wasm.sound_take(sound, session); return; }\n');
  if (seed === 'sound-close-waits' && name === 'sound.mjs') return swap('close: () => {', 'close: async () => { await controller.ready;');
  if (seed === 'sound-reopen' && name === 'sound.mjs') return swap("if (opened.state === 'closed' && current())", "if (false)");
  return source;
}

export function ringSeed(source, seed) {
  const swap = (from, to) => { if (!source.includes(from)) throw Error(`seed source missing: ${seed}`); return source.replace(from, to); };
  if (seed === 'encoder-token') return source.replace('bind({wasm,pointer,draw:', 'bind({wasm,pointer,frame:()=>Object.freeze({}),draw:');
  if (seed === 'queued-borrow') return source.replace('if(encoded){work.bytes=work.bytes.slice();work.owned=true;}', 'if(encoded)work.owned=true;');
  if (seed === 'picture') return swap('this.#enqueue(id,bytes,{arenaLength:output_arena_len(pointer),staging:!!output_staged(pointer)});', `for(let i=0;i<bytes.length-4;i++)if(bytes[i]===60&&bytes[i+1]===90&&bytes[i+2]===200&&bytes[i+3]===255)bytes[i]=255;
        this.#enqueue(id,bytes,{arenaLength:output_arena_len(pointer),staging:!!output_staged(pointer)});`);
  if (seed === 'encoder-module') return source.replace("if(!(module instanceof WebAssembly.Module))throw Error('encoder module required; fix: pass a compiled WebAssembly.Module');", "if(!(module instanceof WebAssembly.Module))return {};");
  if (seed === 'encoder-pointer') return source.replace("||'pointer' in options", '');
  if (seed === 'arena-borrow') return source.replace('if(work.encoded&&!work.owned)work.frame.bytes=work.frame.bytes.slice();', '');
  if (seed === 'unpresented') return swap('commandEncoder().copyTextureToTexture({texture:t.value},{texture:s.context.getCurrentTexture()},{width,height});', '');
  if (seed === 'arena-copy') return source.replace('r.at=16;r.end=end;', 'frameCopy(bytes);r.at=16;r.end=end;').replace('const visitCommand=readCommand;', 'const visitCommand=readCommand; const frameCopy = bytes => bytes.slice();');
  return source;
}

/** A game's own page as its check page: it loads the probes (`?wasm=`) and a refusal table (`?table=`) by query, and its host imports the check module from beside the page. */
export function probing(host, worker, html, module) {
  worker = besidePage(worker).replace('// Test worker seam.', "let testTable = '';")
    .replace('const { canvas, facts, options } = data;', "const { canvas, facts, options } = data; testTable = options.table ?? '';").replace("readSidecar(new URL('./refusals.json', import.meta.url), lifetime.signal)", "readSidecar(new URL(testTable || './refusals.json', import.meta.url), lifetime.signal)");
  host = checkHost(host);
  return { worker, messages: {}, host: module ? host.replace(`'${module}'`, `'.${module}'`) : host, html };
}

/** Seeds any game's browser check must refuse: the first key of its description's table does nothing, its start drops its last argument, or no frame reaches the canvas (`ringSeed`). */
export const pageSeeds = ['away-untold', 'away-show-untold', 'away-clock-back', 'away-first-wall', 'away-write-time', 'away-hidden-start', 'away-start-show', 'page-record-unbounded', 'page-narrower', 'key-does-nothing', 'start-dropped', 'unpresented', 'resume-always', 'publish-every-frame', 'publish-change-only', 'publish-unchecked-send', 'publish-canvas-keys', 'embed-stale-values', 'embed-call-publication', 'embed-ack-early', 'embed-post-await', 'embed-ready-early', 'embed-close-await', 'device-key-dropped'];
export function pageSeed(game, seed) {
  if (seed === 'resume-always') return { ...game, package: 'exact-game-web-fixture', entry: 'kept' };
  if (seed === 'device-key-dropped') return { ...game, deviceSeed: seed };
  if (seed === 'key-does-nothing') { const [[code]] = Object.entries(game.keys); return { ...game, keys: { ...game.keys, [code]: 'seeded-nothing' } }; }
  if (seed !== 'start-dropped') return game;
  const properties = parseAst(`(${game.startText})`).body[0].expression.properties;
  if (properties.length < 2) throw Error('seed source missing: start-dropped needs two arguments');
  const [before, last] = properties.slice(-2);
  return { ...game, startText: game.startText.slice(0, before.end - 1) + game.startText.slice(last.end - 1) };
}

/** Seeds of a delivery's worker, which its build's preservation check must refuse; true where one applies. */
export function deliverySeed(sources, seed) {
  if (seed === 'drop-barrier-case') sources['./worker.mjs'] = sources['./worker.mjs'].replace("case 'barrier': return;", '');
  if (seed === 'rename-advance-field') sources['./worker.mjs'] = sources['./worker.mjs'].replaceAll('data.n', 'data.steps');
  // A host that takes any early worker, or that leaves the worker of a start that failed running (`tests/start.mjs`).
  const host = (from, to) => { if (!sources['./host.mjs'].includes(from)) throw Error(`seed source missing: ${seed}`); sources['./host.mjs'] = sources['./host.mjs'].replace(from, to); };
  const worker = (from, to) => { if (!sources['./worker.mjs'].includes(from)) throw Error(`seed source missing: ${seed}`); sources['./worker.mjs'] = sources['./worker.mjs'].replace(from, to); };
  if (seed === 'away-untold') worker('while (wall < now)', 'while (false)');
  if (seed === 'away-show-untold') worker('current(); tellAway(); attend();', 'current(); attend();');
  if (seed === 'away-clock-back') worker('wall = Math.max(wall, Date.now())', 'wall = Date.now()');
  if (seed === 'away-first-wall') worker('wall = Math.max(wall, Date.now())', 'wall = wall || Date.now()');
  if (seed === 'away-hidden-start') worker('wall = Number.isSafeInteger(mark)', 'suspended = !!options.hidden; wall = Number.isSafeInteger(mark)');
  if (seed === 'away-start-show') host('ready = true; await request', 'ready = true; if (document.hidden) await request');
  if (seed === 'page-narrower') host('return { width: box.width, height: box.height', 'return { width: box.width - 1, height: box.height');
  if (seed === 'away-write-time' || seed === 'page-record-unbounded') {
    const from = seed === 'away-write-time' ? 'resume.wall = captured.wall;' : 'text.length > 256';
    const to = seed === 'away-write-time' ? 'resume.wall = Date.now();' : 'text.length > 1e9';
    if (!sources['./store.mjs']?.includes(from)) throw Error(`seed source missing: ${seed}`);
    sources['./store.mjs'] = sources['./store.mjs'].replaceAll(from, to);
  }
  if (seed === 'publish-every-frame') worker("true && publish();", "if (bridge) bridge = wasm.bridge_new(pointer, true); true && publish();");
  if (seed === 'publish-canvas-keys') sources['./host.mjs'] = sources['./host.mjs'].replaceAll('options.keyTarget ?? canvas', 'canvas');
  if (seed === 'publish-unchecked-send') host('size = encodedSize(value,', "if (topic === 'add' && typeof value?.amount !== 'number') value = { amount: 0 }; size = encodedSize(value,");
  if (seed === 'publish-change-only') {
    sources['./host.mjs'] = 'const previous = new Map();\n' + sources['./host.mjs'];
    host('else callback?.(row.name, value);', 'else if (row.kind || previous.get(row.name) !== String(row.payload)) { callback?.(row.name, value); previous.set(row.name, String(row.payload)); }');
  }
  const embed = (from, to) => { if (!sources['./embed.mjs']?.includes(from)) throw Error(`seed source missing: ${seed}`); sources['./embed.mjs'] = sources['./embed.mjs'].replace(from, to); };
  if (seed === 'embed-stale-values') embed('else candidate[name] = converters[name](value);', "else if (name === 'count' || !Object.hasOwn(candidate, name)) candidate[name] = converters[name](value);");
  if (seed === 'embed-call-publication') embed('changed = true;', 'changed = true; options.onRecord?.({ [name]: candidate[name] }, ++sequence);');
  if (seed === 'embed-ack-early') embed('    acknowledge = done;', '    done(); acknowledge = undefined;');
  if (seed === 'embed-post-await') embed('const post = text => {', 'const post = async text => {');
  if (seed === 'embed-ready-early') embed('const opening = open(', 'resolveReady(true); const opening = open(');
  if (seed === 'embed-close-await') embed('const close = () => {', 'const close = async () => {');
  if (seed === 'early-any') host('if (worker?.url !== url) {', 'if (!worker) {');
  if (seed === 'start-kept') host('abort.abort(); worker.terminate(); throw error;', 'throw error;');
  return seed.startsWith('away-') || seed.startsWith('page-') || ['publish-every-frame', 'publish-change-only', 'publish-unchecked-send', 'publish-canvas-keys', 'embed-stale-values', 'embed-call-publication', 'embed-ack-early', 'embed-post-await', 'embed-ready-early', 'embed-close-await', 'drop-barrier-case', 'rename-advance-field', 'early-any', 'start-kept'].includes(seed);
}
