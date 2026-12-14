import assert from 'node:assert/strict';
import {existsSync, readFileSync} from 'node:fs';
import {join} from 'node:path';
import {seedChunk} from '../route-loading/literal-browser.mjs';
import {documentFor} from '../routes-publication.mjs';
import {routeScripts} from '../support/route-scripts.mjs';

const outside = '<!doctype html><title>Outside</title><p>Outside</p>';

export function attachProbe(source, anchor, code, before = false, name = 'browser probe') {
  const parts = source.split(anchor);
  if (parts.length !== 2) {
    throw Error(`${name} needs exactly one anchor ${JSON.stringify(anchor)}, found ${parts.length - 1}`);
  }
  return parts.join(before ? code + anchor : anchor + code);
}
const evictionAnchor = 'regionViews=new Map(),regionLoads=new Map();';
const retirementAnchor = 'if(!pending)routePop(target);';
const retirementWorkAnchor = 'function routeRetire(value){';
const scalarLookupAnchor = "const state=e.index<at&&e.url?.split('#',1)[0]===url&&(e.getState());";
const arrivalFocusAnchor = 'const node=routeVisible(heading)?heading:pane;';

export const probeAnchors = [evictionAnchor, retirementAnchor, retirementWorkAnchor, scalarLookupAnchor, arrivalFocusAnchor];

export function reloadClamp(html,css) {
  const parts = html.split('</head>');
  assert.equal(parts.length,2,'late reload needs exactly one head boundary');
  return parts.join(`<style id="late-reload-content">${css}</style></head>`);
}

function mutation({seed, fixture}) {
  if (typeof seed === 'function') return seed;
  if (seed === 'eager-retirement' && fixture === undefined) {
    return source => attachProbe(source, retirementAnchor, 'if(target)routeRetire(nav);', true);
  }
  if (seed === 'retirement-overwork' && fixture === undefined) {
    return source => attachProbe(source, retirementWorkAnchor,
      'if(confirmed&&confirmed!==value)for(const [,stack] of value.tabs)for(const visit of stack)$work.retirementVisits++;');
  }
  if (seed === 'forward-read') return source => attachProbe(source, scalarLookupAnchor, 'if(e.index>at)e.getState();', true);
  if (seed === 'pop-rescan') return source => attachProbe(source, scalarLookupAnchor, 'navigation.entries();');
  if (seed === 'scroll-on-focus') return source => attachProbe(source, arrivalFocusAnchor,
    'if(node)node.focus=()=>HTMLElement.prototype.focus.call(node);');
}

export function serve(site, config = {}) {
  const manifest = join(site, 'matrix-regions.json');
  const regions = existsSync(manifest) ? JSON.parse(readFileSync(manifest, 'utf8')) : undefined;
  const probe = config.evict ? {
    anchor: evictionAnchor,
    code: "matrix.evictRegion=name=>{regionLoads.delete(name);return regionViews.delete(name);};",
  } : config.chunkSeed;
  const chunk = probe && seedChunk(site, regions[probe.module ?? 'continuation'],
    source => attachProbe(source, probe.anchor, probe.code, probe.before, probe.name));
  const scripts = routeScripts();
  const pending = [];
  const state = {
    hold:false, requests:[], rowData:0, regions, destination:regions?.templates.other,
    release() {
      this.hold = false;
      for (const request of pending.splice(0)) request();
    },
  };
  const server = Bun.serve({hostname:'127.0.0.1',port:0, async fetch(request) {
    const {pathname, search} = new URL(request.url);
    if (pathname === '/__outside') return new Response(outside, {headers:{'content-type':'text/html'}});
    if (pathname === '/__visit-argument' && search === '' && request.method === 'POST') {
      const {id} = await request.json();
      return Response.json({label:id});
    }
    const asset = pathname.startsWith('/regions/') || pathname === '/__hold' || pathname === '/__private-row-data';
    const directory = state.site ?? site;
    if (asset) {
      if (state.hold) {
        state.requests.push(pathname);
        await new Promise(resolve=>pending.push(resolve));
      }
      if (pathname === '/__hold') return new Response('ready');
      if (pathname === '/__private-row-data') {state.rowData++;return Response.json({id:'RowKeyProbe-N7q4'});}
      if (pathname !== chunk?.path) return scripts.region(directory, pathname);
      return new Response(chunk.body, {headers:{'content-type':'text/javascript'}});
    }
    const table = JSON.parse(readFileSync(join(directory, 'routes.json'), 'utf8'));
    const row = documentFor(table, pathname+search);
    let html = readFileSync(join(directory, row.document), 'utf8');
    state.press = regions?.entries[row.document]?.press && regions.press;
    if (state.clamp) html = reloadClamp(html, state.clamp);
    if (chunk) html = chunk.seal(html);
    const edit = state.seed ?? mutation(config);
    if (edit) html = scripts.edit(directory, html, source => edit(source, pathname));
    return new Response(html, {status:row.status??200, headers:{'content-type':'text/html'}});
  }});
  return {state, origin:server.url.origin, stop(){state.release();server.stop(true);}};
}
