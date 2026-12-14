import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { availableParallelism } from 'node:os';
import { documentFor } from '../routes-publication.mjs';
import { editActivation, exactlyOne } from '../support/reply-script.mjs';
import { routeScripts } from '../support/route-scripts.mjs';
import { height, reply, width } from './generate.mjs';

function countExceptions(html) {
  return editActivation(html, nodes => {
    const turn = exactlyOne(nodes.filter(node => node.type === 'FunctionDeclaration' && node.id?.name === 'turn'), 'turn function');
    const {handler} = exactlyOne(turn.body.body.filter(statement => statement.type === 'TryStatement' && statement.handler), 'turn catch');
    const end = handler.body.end - 1;
    return [[end, end, `window.turnCaught.push(${handler.param.name}.message);`]];
  });
}

export function site(root) {
  const pages = new Map(), failures = [], tables = new Map(), shared = new Map();
  const scripts = routeScripts();
  const server = Bun.serve({
    hostname:'127.0.0.1', port:0, idleTimeout:0,
    fetch(request) {
      const url = new URL(request.url);
      const key = url.hostname.split('.')[0];
      if (url.pathname.startsWith('/__turn/')) {
        const origin = request.headers.get('origin');
        const work = origin && pages.get(new URL(origin).hostname.split('.')[0])?.work;
        if (!work) return new Response('The request has no test document', {status:404});
        return new Promise(resolve => {
          work.push({
            url:url.pathname, aborted:() => request.signal.aborted,
            release:() => resolve(Response.json(url.pathname.includes('/detail-rows/') ? 'Ready' : reply, {
              headers:{'access-control-allow-origin':origin,'cache-control':'no-store'},
            })),
          });
        });
      }
      const page = pages.get(key);
      if (!page) return new Response('The document has no fixture', {status:404});
      if (url.pathname === '/favicon.ico') return new Response(null,{status:204});
      const dir = join(root,'sites',page.fixture,page.mode);
      try {
        if (url.pathname.startsWith('/regions/')) return scripts.region(dir, url.pathname);
        if (!tables.has(dir)) tables.set(dir, JSON.parse(readFileSync(join(dir,'routes.json'),'utf8')));
        const table = tables.get(dir);
        const row = Array.isArray(table) ? documentFor(table,url.pathname + url.search)
          : {document:table[url.pathname + url.search]};
        if (row.redirect) return Response.redirect(new URL(row.redirect,url),row.status);
        if (!row.document) throw Error(`No published document for ${url.pathname}`);
        const path = join(dir,row.document);
        const {documents} = page;
        const variant = `${path}:${page.instrument ? 'counted' : 'plain'}`;
        if (!documents.has(variant)) {
          const edit = page.instrument
            ? source => countExceptions(page.mutate ? page.mutate(source) : source)
            : page.mutate;
          const html = readFileSync(path,'utf8');
          documents.set(variant, scripts.edit(dir, page.editDocument ? page.editDocument(html) : html, edit));
        }
        const headers = {'content-type':'text/html','cache-control':'no-store'};
        if (page.cold) headers['content-security-policy'] = "script-src 'none'";
        return new Response(documents.get(variant), {status:row.status ?? 200,headers});
      } catch (error) {
        failures.push(`${page.fixture}/${page.mode}/${url.pathname}: ${error.message}`);
        return new Response(error.message, {status:500});
      }
    },
  });
  let serial = 0;
  const origin = `http://127.0.0.1:${server.port}`;
  return {
    origin, failures,
    open(job) {
      const name = `case-${serial++}`;
      const work = [];
      // Two seeds can share a function name but require different script digests.
      const documents = job.mutate || job.editDocument ? new Map() : shared;
      pages.set(name, {...job,work,documents});
      return {
        url:`http://${name}.turn.localhost:${server.port}${job.entry}`,
        work,
        publish(fixture) {
          pages.set(name, {...job,fixture,work,documents});
        },
        close() {
          for (const request of work) request.release();
          pages.delete(name);
        },
      };
    },
    close: () => server.stop(true),
  };
}

function initialize(historyAudit) {
  if (historyAudit) {
    window.appHistoryBytes = 0;
    const encoder = new TextEncoder();
    const presentation = new Set(['scope','router','scroll','focus','focusVisit','focusFrame']);
    const updateCurrentEntry = navigation.updateCurrentEntry;
    navigation.updateCurrentEntry = function(options) {
      const result = updateCurrentEntry.call(this,options);
      for (const [key,value] of Object.entries(options.state)) {
        if (presentation.has(key)) continue;
        if (key === 'kept' && value && Object.values(value).every(row => Array.isArray(row) &&
          row.length <= 1 && row.every(local => local === 0 || local === 1))) continue;
        const bytes = encoder.encode(typeof value === 'string' ? value : JSON.stringify(value));
        window.appHistoryBytes += encoder.encode(key).length + bytes.length;
      }
      return result;
    };
  }
  window.turnCaught = [];
  window.turnVisible = node => !node.closest('[inert],[hidden]') && getComputedStyle(node).visibility === 'visible'
    && (node.getClientRects().length > 0 || getComputedStyle(node).display === 'contents');
  window.turnNode = id => [...document.querySelectorAll(`[data-testid="${CSS.escape(id)}"]`)].find(window.turnVisible);
}

function snapshot({extraRead,historyAudit}) {
  const state = {}, nodes = {}, lists = {}, sections = {}, mounted = [], visibleVisits = [];
  const sorted = object => Object.fromEntries(Object.keys(object).sort().map(key => [key,object[key]]));
  const rows = document.querySelectorAll('[data-testid]');
  let inspected = 0;
  for (const n of rows) {
    inspected++;
    const id = n.dataset.testid, facts = {};
    const visit = id.startsWith('visit-') && id !== 'visit-label' && id !== 'visit-field';
    if (visit) mounted.push(id);
    if (!window.turnVisible(n)) continue;
    if (visit) visibleVisits.push(id);
    if (n.matches('button,span,p,h1,h2,h3,h4,h5,h6') || n.matches('div') && !n.children.length) facts.text = n.textContent;
    if (n.hasAttribute('aria-label')) facts['aria-label'] = n.getAttribute('aria-label');
    if (n.hasAttribute('aria-selected')) facts['aria-selected'] = n.getAttribute('aria-selected') === 'true';
    if (id === 'choice') {
      facts.value = n.value;
      facts.options = Array.from(n.options).filter(o=>!o.hasAttribute('data-control-blank')).map(o=>o.value);
    }
    if (id === 'search') facts.value = n.value;
    if (id === 'visit-field') continue;
    if (id.startsWith('list-')) lists[id] = [];
    if (id.startsWith('section-')) sections[id] = [];
    const owner = n.parentElement?.closest('[data-testid^="list-"],[data-testid^="section-"]')?.dataset.testid;
    if (owner && (lists[owner] || sections[owner])) (lists[owner] ?? sections[owner]).push(id);
    if (id.startsWith('state-') && id !== 'state-cart-label') {
      const name = id.slice('state-'.length);
      const text = n.textContent;
      state[name] = text === 'true' || text === 'false' ? text === 'true'
        : ['cart','own'].includes(name) && /^\d+$/.test(text) ? Number(text) : text;
    }
    if (Object.keys(facts).length || id.startsWith('state-')) nodes[id] = sorted(facts);
  }
  if (extraRead) for (const node of rows) {
    inspected++;
    window.turnVisible(node);
  }
  const raw = navigation.currentEntry.getState()?.router;
  const shape = entry => [...entry.slice(0,4),entry[4].filter(value => value !== ''),entry[5]];
  const router = !raw ? null : {
    next:raw.next,
    tab:raw.tab ?? raw.stack[0]?.[3],
    tabs:raw.tabs ? raw.tabs.map(([name,stack]) => [name,stack.map(shape)])
      : [[raw.stack[0]?.[3],raw.stack.map(shape)]],
  };
  const field = historyAudit ? window.turnNode('search') : null;
  return {
    url:location.pathname + location.search + location.hash, router,
    nodes:sorted(nodes), state:sorted(state), lists:sorted(lists), sections:sorted(sections),
    mounted, visibleVisits, inspected, records:rows.length,
    focus:document.activeElement?.dataset.testid ?? null,
    exceptions:window.turnCaught.length, error:window.turnCaught.at(-1),
    verdict:document.body.exact?.verdict, turns:document.body.turnWork?.turns,
    ...(historyAudit ? {
      appBytes:window.appHistoryBytes,
      field:field && {type:field.type,autocomplete:field.autocomplete},
    } : {}),
  };
}

async function waitFor(predicate, description) {
  for (let count = 0; count < 100; count++) {
    if (predicate()) return;
    await Bun.sleep(5);
  }
  throw Error(description);
}

export async function drive(browser, host, jobs) {
  const chromium = browser.browser.browserType().name() === 'chromium';
  const workers = Math.min(chromium ? 12 : 4, availableParallelism(), jobs.length);
  const traces = Array(jobs.length);
  let index = 0;
  await Promise.all(Array.from({length:workers}, async () => {
    const context = await browser.newContext({viewport:{width,height}});
    try {
      const page = await context.newPage();
      const cdp = chromium ? await context.newCDPSession(page) : null;
      await page.addInitScript(initialize,jobs.some(job=>job.historyAudit));
      let errors = [], requests = [];
      page.on('pageerror', e => errors.push(e.message));
      page.on('request', request => {
        if (request.url().startsWith(host.origin + '/__turn/')) requests.push(request);
      });
      while (index < jobs.length) {
        const i = index++, job = jobs[i];
        const served = host.open(job);
        errors = [];
        requests = [];
        const trace = {...job, steps:[], frames:[], errors};
        traces[i] = trace;
        const started = performance.now();
        try {
          const response = await page.goto(served.url,{waitUntil:'domcontentloaded',timeout:10000});
          if (response?.status() !== 200) throw Error(`Publication returned HTTP ${response?.status()}`);
          await cdp?.send('Page.resetNavigationHistory');
          const read = async () => {
            const frame = await page.evaluate(snapshot,{extraRead:job.mutateRead,historyAudit:job.historyAudit});
            return {...frame,work:requests.length};
          };
          let finished = 0;
          trace.frames.push(await read());
          for (const step of job.steps) {
            const before = trace.frames.at(-1), stepStart = performance.now();
            let sent = step, dispatched = false;
            if (step.op === 'press') {
              if (job.seed.startsWith('member:') && (step.id.startsWith('add-') || job.fixture === 'back-members')) {
                dispatched = await pressAt(page,step.id);
              } else {
                dispatched = await page.evaluate(id => {
                  const node = window.turnNode(id);
                  if (!node) return false;
                  node.click();
                  return true;
                },step.id);
              }
              if (step.id === 'back') await settle(page);
            } else if (step.op === 'type') {
              dispatched = await page.evaluate(() => {
                const field = window.turnNode('search');
                if (!field) return false;
                field.focus();
                field.setSelectionRange(field.value.length,field.value.length);
                return true;
              });
              if (dispatched) await page.keyboard.insertText('x');
            } else if (step.op === 'browser-back' || step.op === 'browser-forward') {
              const delta = step.op === 'browser-back' ? -1 : 1;
              const history = cdp ? await cdp.send('Page.getNavigationHistory') : await page.evaluate(() => ({
                currentIndex:navigation.currentEntry.index,
                entries:navigation.entries().map(entry => ({url:entry.url})),
              }));
              const target = history.entries[history.currentIndex + delta];
              const url = target && new URL(target.url);
              sent = {...step,target:url && url.pathname + url.search + url.hash};
              if (target) {
                dispatched = true;
                await page.evaluate(async delta => {
                  const result = delta < 0 ? navigation.back() : navigation.forward();
                  try { await result.finished; }
                  catch (error) {
                    if (error.name !== 'AbortError') throw error;
                  }
                },delta);
              }
            } else if (step.op === 'reload') {
              if (step.foreign) {
                const stored = await page.evaluate(accepted => {
                  navigation.updateCurrentEntry({state:{...navigation.currentEntry.getState(),accepted}});
                  return navigation.currentEntry.getState().accepted;
                },step.foreign);
                if (stored !== step.foreign) throw Error('The foreign history field was not installed');
              }
              if (step.deploy) served.publish(step.deploy);
              await page.reload({waitUntil:'domcontentloaded',timeout:10000});
              finished = before.work;
            } else if (step.op === 'finish') {
              const request = requests[finished];
              if (request) {
                await waitFor(() => served.work.length > finished,
                  'The browser announced a resource request that the server did not receive');
                const delivery = served.work[finished++];
                const beforeReply = job.auditReplies ? await page.evaluate(() => ({
                  deliveries:document.body.replyProbeDelivered(), view:document.body.readReplyState(),
                })) : null;
                delivery.release();
                const response = await request.response();
                if (response) await response.finished();
                sent = {...step,aborted:delivery.aborted() || request.failure() !== null};
                if (beforeReply && !sent.aborted) {
                  await page.waitForFunction(count => document.body.replyProbeDelivered() > count, beforeReply.deliveries);
                }
                await settle(page);
                if (job.auditReplies) {
                  const observed = await page.evaluate(() => document.body.readReplyState());
                  (trace.replies ??= []).push({
                    step:trace.steps.length, aborted:sent.aborted,
                    abortPreserved:sent.aborted && JSON.stringify(beforeReply.view) === JSON.stringify(observed),
                    ...observed,
                  });
                }
              }
            } else throw Error(`Unknown generated step ${step.op}`);
            const after = await read();
            if(job.historyAudit)after.ms = performance.now() - stepStart;
            if (step.id === 'start' && after.work > before.work) {
              await waitFor(() => served.work.length >= after.work,
                'The server did not receive the started resource request');
            }
            const refused = dispatched && after.turns > before.turns && after.verdict === 'CommitRefused';
            trace.steps.push(sent);
            trace.frames.push({...after,dispatched,refused});
          }
        } catch (error) {
          trace.errors.push(error.message);
        } finally {
          trace.elapsed = performance.now() - started;
          // Navigate away before opening the next document so held requests
          // cannot answer a later schedule on this carrier.
          await page.goto('about:blank',{waitUntil:'commit'}).catch(error => trace.errors.push(error.message));
          served.close();
        }
      }
    } finally {
      await context.close();
    }
  }));
  return traces;
}

async function pressAt(page, id) {
  const point = await page.evaluate(id => {
    const node = window.turnNode(id);
    if (!node) return null;
    node.scrollIntoView({block:'nearest'});
    const rect = node.getBoundingClientRect();
    return [rect.x + rect.width / 2, rect.y + rect.height / 2];
  },id);
  if (!point) return false;
  await page.mouse.click(...point);
  return true;
}

const settle = page => page.evaluate(() => new Promise(resolve => setTimeout(resolve, 0)));
