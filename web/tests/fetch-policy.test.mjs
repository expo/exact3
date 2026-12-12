// Non-transactional (`resource.js`) and transactional (`request-transport.js`)
// fetch policy and streaming 64 MiB body ceiling checks (LLP 1241 / I020 / I026 / I027).
import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';

const root = resolve(import.meta.dir, '../..');
const resourceJs = readFileSync(resolve(root, 'web/src/resource.js'), 'utf8');
const requestTransportJs = readFileSync(resolve(root, 'web/src/request-transport.js'), 'utf8');
const routeRequestsRs = readFileSync(resolve(root, 'web/src/route_requests.rs'), 'utf8');

function runResourceCarry({ source = resourceJs, fetchImpl, limitOverride } = {}) {
  const code = limitOverride ? source.replaceAll('67108864', String(limitOverride)) : source;
  const rootNode = { isConnected: true };
  const resources = [{
    gate: () => true,
    decode: v => v,
    request: () => ({ method: 'GET', url: 'https://api.example/items', headers: [], body: '' }),
  }];
  const context = vm.createContext({
    r: rootNode,
    resources,
    render() {},
    crypto,
    AbortController,
    TextDecoder,
    fetch: fetchImpl,
  });
  vm.runInContext(code, context);
  return { rootNode, resources, refresh: () => context.ask(0, true) };
}

function buildTransportFn({ source = requestTransportJs, limitOverride } = {}) {
  const options = "const options={method:request.method,headers:request.headers,body:request.body||undefined,signal:controller.signal,redirect:'error',credentials:'omit'};if(request.method==='GET')options.cache=forced?'reload':'default';";
  let body = source.trim()
    .replaceAll(/\/\*reply\{\*\/[\s\S]*?\/\*\}else\{\*\/([\s\S]*?)\/\*\}reply\*\//g, '$1')
    .replace('/*request.options*/', options)
    .replace('/*request.dispatch*/', 'return ')
    .replace('/*request.finish*/', '');
  if (limitOverride != null) body = body.replaceAll('67108864', String(limitOverride));
  return body;
}

function streamingResponse(chunks, status = 200) {
  let index = 0, cancelled = false;
  const body = {
    getReader() {
      return {
        async read() {
          if (index >= chunks.length) return { done: true, value: undefined };
          return { done: false, value: chunks[index++] };
        },
        async cancel() { cancelled = true; },
        releaseLock() {},
      };
    },
  };
  return {
    response: {
      status,
      body,
      async text() {
        throw new Error('unbounded response.text() must not be called when streaming body exists');
      },
    },
    wasCancelled: () => cancelled,
    chunksRead: () => index,
  };
}

test('resource traces stay bounded without reviving old capabilities', () => {
  const { rootNode: { exact }, refresh } = runResourceCarry({ fetchImpl: () => new Promise(() => {}) });
  const [first] = exact.capabilities;
  const reply = { status: 200, body: '[]' };
  refresh();
  const second = exact.capabilities.at(-1);
  expect(exact.deliver(second, reply)).toBe('Accepted');
  for (let i = 0; i < 200; i++) {
    refresh();
    refresh();
    expect(exact.deliver(exact.capabilities.at(-1), reply)).toBe('Accepted');
  }
  for (const rows of [exact.capabilities, exact.work, exact.deliveries, exact.cancelled]) {
    expect(rows).toHaveLength(64);
  }
  expect(exact.deliver(first, reply)).toBe('Cancelled');
  expect(exact.deliver(second, reply)).toBe('Consumed');
  expect(exact.deliver({ ...second }, reply)).toBe('UnknownCapability');
});

test('resource.js carry sets redirect:error and credentials:omit and enforces streaming body limit', async () => {
  const calls = [];
  const { response, wasCancelled, chunksRead } = streamingResponse([
    new Uint8Array([91, 49, 44, 50, 44, 51, 93]), // 7 bytes
    new Uint8Array([91, 49, 44, 50, 44, 51, 93]), // 14 bytes -> exceeds 10-byte test limit
    new Uint8Array([91, 49, 44, 50, 44, 51, 93]), // should never be read
  ]);
  const { rootNode, resources } = runResourceCarry({
    limitOverride: 10,
    fetchImpl: async (url, init) => {
      calls.push({ url, init });
      return response;
    },
  });
  await new Promise(r => setTimeout(r, 10));
  expect(calls).toHaveLength(1);
  expect(calls[0].init.redirect).toBe('error');
  expect(calls[0].init.credentials).toBe('omit');
  expect(wasCancelled()).toBe(true);
  expect(chunksRead()).toBe(2);
  expect(resources[0].failed).toBe(true);
  expect(resources[0].failure[0]).toBe('refused');
  expect(rootNode.exact.deliveries[0].kind).toBe('Refused');
});

test('resource.js carry decodes valid streaming UTF-8 body within limit and keeps text() fallback', async () => {
  const encoder = new TextEncoder();
  const payload = encoder.encode('[{"name":"café"}]');
  const { response } = streamingResponse([payload.subarray(0, 12), payload.subarray(12)]);
  const { resources } = runResourceCarry({
    fetchImpl: async () => response,
  });
  await new Promise(r => setTimeout(r, 10));
  expect(resources[0].failed).toBe(false);
  expect(resources[0].value).toEqual([{ name: 'café' }]);

  // Hostless double without response.body (text()-only response) still works and checks limit.
  const { resources: textRes } = runResourceCarry({
    fetchImpl: async () => ({ status: 200, text: async () => '[{"ok":true}]' }),
  });
  await new Promise(r => setTimeout(r, 10));
  expect(textRes[0].failed).toBe(false);
  expect(textRes[0].value).toEqual([{ ok: true }]);
});

test('request-transport.js enforces streaming 64 MiB response body ceiling and cancels oversized stream', async () => {
  const body = buildTransportFn({ limitOverride: 10 });
  const { response, wasCancelled, chunksRead } = streamingResponse([
    new Uint8Array(6),
    new Uint8Array(6),
    new Uint8Array(6),
  ]);
  const fn = new Function('fetch', `return function fetchRequest(request,controller,forced){${body}}`)(async () => response);
  const reply = await fn({ method: 'GET', url: 'https://api.example/rows', headers: [], body: '' }, new AbortController(), false);
  expect(wasCancelled()).toBe(true);
  expect(chunksRead()).toBe(2);
  expect(reply.kind).toBe('Refused');

  // Within limit: decodes UTF-8 across chunk boundaries.
  const bytes = new TextEncoder().encode('{"title":"héllo"}');
  const okStream = streamingResponse([bytes.subarray(0, 11), bytes.subarray(11)]);
  const okFn = new Function('fetch', `return function fetchRequest(request,controller,forced){${buildTransportFn()}}`)(async () => okStream.response);
  const okReply = await okFn({ method: 'GET', url: 'https://api.example/rows', headers: [], body: '' }, new AbortController(), false);
  expect(okReply).toEqual({ status: 200, body: '{"title":"héllo"}' });
});

test('seeded: removing redirect:error or credentials:omit from resource.js is refused', () => {
  expect(resourceJs).toContain(",redirect:'error',credentials:'omit'");
  const seeded = resourceJs.replace(",redirect:'error',credentials:'omit'", '');
  expect(seeded).not.toBe(resourceJs);
  const calls = [];
  runResourceCarry({
    source: seeded,
    fetchImpl: async (url, init) => {
      calls.push(init);
      return { status: 200, text: async () => '[]' };
    },
  });
  expect(calls[0].redirect).toBeUndefined();
  expect(calls[0].credentials).toBeUndefined();
  expect(routeRequestsRs).toContain("redirect:'error',credentials:'omit'");
});
