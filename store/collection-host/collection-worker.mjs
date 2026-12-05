const empty = new Uint8Array();
const hostFailure = reason => ({kind: 'HostFailure', reason});
const refusal = error => error?.kind ? error : hostFailure(String(error));
const refusedReply = error => ({ok: false, refusal: refusal(error)});
const replyWith = (value = null, preparation) => ({ok: true, value, ...(preparation && {preparation})});

function uint(value) {
  if (typeof value !== 'bigint' || value >> 64n) throw TypeError('expected a u64');
  return value;
}

function u32(value) {
  if ((Number(value) >>> 0) !== value) throw TypeError('expected a u32');
  return value;
}

function sourceRequest({op, source, collection, key, bytes, span, ticket}) {
  switch (op) {
    case 'resume': return [0, empty, BigInt(u32(source))];
    case 'lookup': return [1, key, BigInt(u32(collection))];
    case 'apply': return [2, bytes];
    case 'coverage': return [4, bytes, BigInt(u32(collection))];
    case 'begin_page': return [5, span, BigInt(u32(collection))];
    case 'cancel_page': return [6, ticket];
    default: throw TypeError(`unknown source operation ${op}`);
  }
}

function viewRequest({op, id, lease, demand, base, open}, projected) {
  switch (op) {
    case 'open': return projected ? [12, demand, uint(BigInt(id))] : [7, demand];
    case 'move_to': return [8, demand, uint(lease)];
    case 'close': return projected && lease === 0n && open !== undefined ? [11, empty, uint(BigInt(open))] : [9, empty, uint(lease)];
    case 'return_credit': return [10, empty, uint(lease), uint(base)];
    default: throw TypeError(`unknown view operation ${op}`);
  }
}

function endPort(port, reply) {
  try { port.postMessage({ended: true, ...reply}); } catch {}
  port.close();
}

export function serve(scope) {
  const {port1, port2} = new MessageChannel();
  let directory, disk;
  const pending = new Map();
  let grant, opening, opened, closing, failed, running, retried;
  let files, wasm, handle, raw, read, delay, timer, serial = 0, codecRetry = 0;
  const memoryView = (ptr, len) => new Uint8Array(wasm.memory.buffer, Number(ptr) >>> 0, Number(len) >>> 0);
  const fields = (count = 3) => new BigUint64Array(wasm.memory.buffer, wasm.details(raw) >>> 0, count);

  function preparation(code, opening) {
    if (!code) return;
    const [first, second, repair] = fields();
    const text = (ptr, length) => new TextDecoder().decode(memoryView(ptr, length));
    const template = wasm.collection_refusal(code);
    const detail = JSON.parse(text(template >> 32n, template & 0xffffffffn), (_, value) =>
      value === 3 ? text(first, second) : [Number(first), first, second][value] ?? value);
    if (opening) detail.duringRepair = repair !== 0n;
    return detail;
  }

  function check(code, opening) {
    if (code) throw preparation(code, opening);
  }

  async function ready(options) {
    const response = await fetch(new URL('./collection.wasm', import.meta.url));
    if (!response.ok) throw Error(`collection.wasm HTTP ${response.status}`);
    const {instance} = await WebAssembly.instantiateStreaming(response, {host: disk.fileImports(() => files, memoryView)});
    wasm = instance.exports;
    handle = wasm.collection_new();
    raw = wasm.collection_raw(handle);
    if (options !== undefined) check(wasm.options(raw, u32(options.sliceBytes),
      uint(options.freezeBytes), uint(options.levelRatio), uint(options.backpressureBytes)));
    return wasm.pool();
  }

  async function open({name, epoch, options}, destroy) {
    if (failed) throw failed;
    if (opened || opening) throw destroy ? {kind: 'Busy'} : {kind: 'Busy', duringRepair: false};
    opening = true;
    read = performance.now();
    delay = 250;
    let module;
    try {
      if (typeof name !== 'string' || !name || name === '.' || name === '..' || /[/\\\0]/.test(name)) throw TypeError('use a single directory name');
      if (!destroy) uint(epoch);
      disk ??= await import('../web-host/file-layer.mjs');
      directory ??= disk.fileSystem(scope);
      module = ready(options);
      module.catch(() => {});
      files = await directory(name, !destroy && module);
      await (files?.load(module) ?? module).finally(() => module);
      if (!files) return replyWith();
      check(destroy ? wasm.destroy(raw) : wasm.collection_open(handle, epoch), !destroy);
      files.info.fresh = fields()[0] !== 0n;
      const served = preparation(wasm.served(raw));
      opened = !destroy;
      return replyWith(opened ? files.info : null, served);
    } catch (error) {
      await module?.catch(() => {});
      const detail = (disk?.refusal ?? refusal)(error);
      if (!destroy) detail.duringRepair ??= false;
      throw detail;
    } finally {
      opening = false;
      if (!opened) release();
    }
  }

  function send({port, id, grant}, reply) {
    const {value, slab} = reply;
    try {
      port.postMessage({id, ...reply}, slab ? [value.buffer, slab] : value instanceof Uint8Array ? [value.buffer] : []);
    } catch (error) {
      if (!grant) throw error;
    }
  }

  function result(target) {
    try {
      check(wasm.collection_result(handle));
      const [ptr, length, lease] = fields(target.port.project && (target.op === 'open' || target.open !== undefined) ? 3 : 2);
      const step = preparation(wasm.collection_preparation(handle)), value = ptr ? memoryView(ptr, length) : null;
      if (target.resume) target.grant.resumed = true;
      return target.port.project?.(value, target, lease, step) ?? replyWith(value?.slice() ?? null, step);
    } catch (error) {
      if (target.op === 'open' && target.port.project) {
        target.grant.cancels.add(target.id);
        try { cancelOpens(target.grant); } catch {}
      }
      return refusedReply(error);
    }
  }

  function cancelOpens(grant) {
    for (const id of grant.cancels) {
      enqueue([11, empty, BigInt(id)], {port: {postMessage() {}}, grant});
      grant.cancels.delete(id);
    }
  }

  function fail(reason) {
    failed = hostFailure(reason);
    for (const target of pending.values()) send(target, target.reply ?? {ok: false, refusal: failed});
    pending.clear();
  }

  function endGrant() {
    if (!grant) return;
    const ended = grant;
    grant = undefined;
    endPort(ended.port);
    if (ended.view) endPort(ended.view);
    for (const [ticket, target] of pending) if (target.grant === ended) pending.delete(ticket);
    if (opened && !failed) wasm.collection_control(handle, 2, 0n);
  }

  function release() {
    clearTimeout(timer);
    try {
      if (handle && !failed) wasm.collection_drop(handle);
      files?.release();
    } finally { files = wasm = handle = opened = failed = closing = retried = undefined; }
  }

  function close() {
    endGrant();
    const target = closing;
    let reply = replyWith();
    try {
      if (!failed) check(wasm.close(raw));
    } catch (error) { reply = refusedReply(error); }
    finally { release(); }
    send(target, reply);
  }

  async function pump() {
    if (running) return;
    running = true;
    try {
      while (!failed) {
        const step = wasm.collection_step(handle);
        if (!step) break;
        if (step === 6) {
          endGrant();
          fail('unknown commit outcome. Close and reopen the store');
          break;
        }
        if (step === 2 || step === 4) {
          const ticket = wasm.collection_ticket(handle) >>> 0, target = pending.get(ticket);
          target.reply ??= result(target);
          if (step === 2) {
            pending.delete(ticket);
            send(target, target.reply);
          }
        }
        if (step === 5) {
          delay = retried ? 0 : 5000;
          retried = true;
        }
        if (grant?.view && wasm.collection_receipt(handle)) {
          const target = {port: grant.view, grant};
          send(target, result(target));
        }
        if (step === 3 || step === 5 || performance.now() - read >= 1000) {
          await files.refresh().catch(() => {});
          read = performance.now();
        }
        await new Promise(resolve => {
          port1.onmessage = resolve;
          port2.postMessage(null);
        });
      }
    } catch (error) {
      fail(`maintenance failed (${error}). Close and reopen the store`);
    } finally { running = false; }
    if (closing) close();
    else if (!failed && delay) timer = setTimeout(() => {
      delay = 0;
      wasm.collection_control(handle, 0, 0n);
      pump();
    }, delay);
  }

  function enqueue([op, bytes, prefix = 0n, base = 0n], target) {
    if (!opened) throw hostFailure('open the store first');
    if (failed) throw failed;
    if (closing) throw hostFailure('wait for close, then reopen');
    if (!(bytes instanceof Uint8Array)) throw TypeError('expected request bytes');
    const len = bytes.length;
    const ptr = wasm.collection_input(raw, op, prefix, base, len);
    if (!ptr) throw {kind: 'Full'};
    memoryView(ptr, len).set(bytes.subarray(0, len));
    const ticket = pending.size ? serial + 1 : 1;
    if (ticket > 0xffffffff) throw {kind: 'Busy'};
    serial = ticket;
    check(wasm.collection_push(handle, ticket));
    pending.set(ticket, target);
    clearTimeout(timer);
    delay = 250;
    retried = false;
    pump();
  }

  async function connect({op, port, key, projection}) {
    const isView = op === 'view-grant';
    if (!opened || failed || closing ||
        (isView ? !grant || grant.key !== key || grant.view : grant)) return endPort(port);
    if (isView) grant.view = port;
    else {
      wasm.collection_control(handle, 3, key);
      grant = {port, key, cancels: new Set()};
    }
    const bound = grant;
    const request = isView ? viewRequest : sourceRequest;
    function receive({data}) {
      if (grant !== bound || closing) return;
      const {id, op, open, lease} = data ?? {};
      const resume = !isView && op === 'resume';
      const target = {port: isView ? bound.view : port, grant: bound, id, op, resume, open: op === 'close' && lease === 0n ? open : undefined};
      try {
        if (!isView && !resume && !bound.resumed) throw hostFailure('resume the source first');
        if (isView && op === 'open') cancelOpens(bound);
        enqueue(request(data, target.port.project), target);
      } catch (error) { send(target, refusedReply(error)); }
    }
    try {
      if (isView && projection) {
        const {bindViewport} = await (codecRetry ? import(`./viewport-slab.mjs?r=${codecRetry}`) : import('./viewport-slab.mjs'));
        if (grant === bound) bindViewport(bound, projection, receive);
      } else port.onmessage = receive;
    } catch (error) {
      codecRetry++;
      delete bound.view;
      endPort(port, refusedReply(error));
    }
  }

  scope.onmessage = async ({data}) => {
    const target = {id: data?.id, port: scope};
    try {
      const op = data?.op;
      switch (op) {
        case 'grant':
        case 'view-grant': await connect(data); return;
        case 'grant-end': if (grant?.key === data.key) endGrant(); return;
        case 'open':
        case 'destroy':
          send(target, await open(data, op === 'destroy'));
          if (opened) pump();
          return;
        case 'close':
          if (!opened || closing) throw hostFailure('open the store first');
          if (!failed) wasm.collection_control(handle, 1, 0n);
          closing = target;
          clearTimeout(timer);
          pump();
          return;
        case 'commit':
          if (data.strict === true && data.bytes instanceof Uint8Array &&
              data.bytes.length === 4 && data.bytes.every(byte => byte === 0)) return enqueue([3, data.bytes], target);
      }
      throw hostFailure(`${op}: use the source port`);
    } catch (error) { send(target, refusedReply(error)); }
  };
}

export function sourceGrant(worker) {
  const key = crypto.getRandomValues(new BigUint64Array(1))[0], terminate = worker.terminate;
  let ended, view;
  function attach(op, receive, endedPort, fields) {
    const {port1: port, port2} = new MessageChannel();
    const pending = new Map();
    let ended, id = 0;
    function end(data = {unknown: true}) {
      if (ended) return;
      ended = data;
      port.close();
      for (const resolve of pending.values()) resolve(data);
      pending.clear();
      if (data.refusal) view = undefined;
      else endedPort?.();
    }
    port.onmessage = ({data}) => {
      if (data.ended) return end(data.refusal ? data : undefined);
      if (data.id === undefined) return receive?.(data);
      pending.get(data.id)?.(data);
      pending.delete(data.id);
    };
    try { worker.postMessage({...fields, op, key, port: port2}, [port2]); }
    catch { port2.close(); end(); }
    return {
      key, end,
      call(op, fields, transfer) {
        return new Promise(resolve => {
          if (ended) return resolve(ended);
          try {
            const ticket = ++id;
            port.postMessage({op, ...fields, id: ticket}, transfer);
            pending.set(ticket, resolve);
          } catch (error) { resolve(refusedReply(error)); }
        });
      },
    };
  }
  const lost = () => source.end(), stop = () => { lost(); terminate.call(worker); };
  const source = attach('grant', undefined, () => {
    ended = true;
    view?.end();
    if (worker.terminate === stop) worker.terminate = terminate;
    worker.removeEventListener('error', lost);
  });
  if (!ended) {
    worker.terminate = stop;
    worker.addEventListener('error', lost);
  }
  return {
    call: source.call,
    end() {
      if (!ended) try { worker.postMessage({op: 'grant-end', key}); } catch {}
      source.end();
    },
    view(receive, closed, fields) {
      if (ended || view) throw Error('use a live grant with no view');
      return view = attach('view-grant', receive, closed, fields);
    },
  };
}

if (typeof WorkerGlobalScope === 'function' && self instanceof WorkerGlobalScope) serve(self);
