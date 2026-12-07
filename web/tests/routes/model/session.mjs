// The web route session as a state machine (LLP 1172.007.000).
//
// A world holds the session, the browser's session history and an abstract screen. `run` applies
// events to it. Nothing here reads a DOM or the Navigation API, so a sequence runs in microseconds
// and its whole state can be compared.
//
// A rule set names the decisions this model exercises. TODAY is what the emitted session does;
// RULE is the decided behaviour; SAME varies D2 for the round-trip comparison.
// A check states each where they differ.
import { isDeepStrictEqual } from 'node:util';

export const TODAY = { ids: 'scope', fallback: 'redo', adopt: 'checked', pending: 'one', supersession: 'write', tabReturn: 'top', kept: 'owner' };
export const RULE = { ids: 'scope', fallback: 'redo', adopt: 'checked', pending: 'one', supersession: 'write', tabReturn: 'visit', kept: 'owner' };
export const FORM = { ...TODAY, kept: 'form' };
export const GO = { ...FORM, fallback: 'go' };
export const SAME = { ...RULE, fallback: 'same' };

const clone = (v) => structuredClone(v);
const pick = (o, keys) => Object.fromEntries(keys.filter((k) => o && k in o).map((k) => [k, o[k]]));
const pathAndQuery = (address) => address.split('#', 1)[0];
const refusal = (reason) => Object.assign(new Error(reason), { refusal: true });

// ---- The routes table. A row is [name, pattern, parent]; a row without a parent is a tab root.
export function table(rows) {
  const routes = rows.map(([name, pattern, parent = null]) => ({
    name, pattern, parent, parts: pattern === '/' ? [] : pattern.slice(1).split('/'),
  }));
  const named = (name) => routes.find((r) => r.name === name);
  const bind = (r, params) => '/' + r.parts.map((p) => (p[0] === ':' ? params[p.slice(1)] : p)).join('/');
  function match(raw) {
    const [path, query] = raw.split('?');
    const segments = path === '/' ? [] : path.slice(1).split('/');
    const route = routes.find((r) => r.parts.length === segments.length
      && r.parts.every((p, i) => (p[0] === ':' ? !!segments[i] : p === segments[i])));
    if (!route) throw refusal('UnknownRoute ' + raw);
    const params = {};
    route.parts.forEach((p, i) => { if (p[0] === ':') params[p.slice(1)] = segments[i]; });
    return { route, params, url: bind(route, params) + (query ? '?' + query : '') };
  }
  // The declared chain, root first. An ancestor is bound to its own captures, read from the leaf.
  function chain(d) {
    const out = [{ route: d.route.name, url: d.url }];
    for (let r = named(d.route.parent); r; r = named(r.parent)) out.unshift({ route: r.name, url: bind(r, d.params) });
    return out;
  }
  return { routes, roots: routes.filter((r) => r.parent === null), match, chain };
}

// ---- The router value and its six verbs, as the runner defines them (`route/src/router.rs`).
export const EMPTY = { tab: '', tabs: [], next: 0 };
const selected = (nav) => nav.tabs.find((t) => t.name === nav.tab);
export const stackOf = (nav) => selected(nav)?.stack ?? [];
export const topOf = (nav) => stackOf(nav).at(-1);
export const visitsOf = (nav) => nav.tabs.flatMap((t) => t.stack);

export function move(T, nav, op, raw, destination) {
  const out = { tab: nav.tab, tabs: nav.tabs.map((t) => ({ name: t.name, stack: [...t.stack] })), next: nav.next };
  const mint = (route, url, tab = out.tab) => ({ id: out.next++, route, url, tab });
  if (op === 'select') {
    const tab = out.tabs.find((t) => t.name === raw);
    if (!tab) throw refusal('select needs a declared tab');
    if (out.tab === raw) tab.stack = tab.stack.slice(0, 1);
    out.tab = raw;
    return out;
  }
  if (op === 'back') {
    const tab = selected(out);
    tab.stack = tab.stack.slice(0, Math.max(1, tab.stack.length - 1));
    return out;
  }
  const d = destination ?? T.match(raw);
  if (op === 'reset') {
    out.tabs = [];
    out.tab = '';
  }
  const chain = op === 'open' || op === 'reset' ? T.chain(d) : null;
  if (!out.tabs.length) {
    for (const r of T.roots) out.tabs.push({ name: r.name, stack: [mint(r.name, r === d.route ? d.url : r.pattern, r.name)] });
  }
  if (op === 'open' || op === 'reset') out.tab = chain[0].route;
  if (op === 'go' && !stackOf(out).some((v) => v.url === d.url)) {
    const other = out.tabs.find((t) => t.name !== out.tab && t.stack.at(-1)?.url === d.url);
    if (other) { out.tab = other.name; return out; }
  }
  const tab = selected(out);
  if (op === 'open' || op === 'reset') {
    tab.stack = chain.map((c, i) => (tab.stack[i]?.url === c.url ? tab.stack[i] : mint(c.route, c.url)));
  } else if (op === 'replace') {
    if (tab.stack.length === 1 && tab.stack[0].route !== d.route.name) throw refusal('replace cannot change the root route');
    const old = tab.stack.at(-1);
    const oldPath = old.url.split('?', 1)[0];
    const newPath = d.url.split('?', 1)[0];
    const sameEntity = old.route === d.route.name && oldPath === newPath;
    tab.stack[tab.stack.length - 1] = { ...old, id: sameEntity ? old.id : out.next++, route: d.route.name, url: d.url };
  } else {
    const found = op === 'go' ? tab.stack.findLastIndex((v) => v.url === d.url) : -1;
    if (found >= 0) tab.stack.length = found + 1;
    else if (op === 'mint' || tab.stack.at(-1).url !== d.url) tab.stack.push(mint(d.route.name, d.url));
  }
  return out;
}

// ---- The world.
// form: 'scalar' keeps every slot with the browser entry; 'expanded' keeps root slots with the
// session and a visit's own slot with the visit, in memory.
export const SCALAR_SCHEMA = { roots: [['count','number']], exclusions: [] };
function publicationFacts(routes, form, schema, rules) {
  const {roots, exclusions = [], query = [], ownInitial = {}, sensitiveField = false, savedPathVersion = 1} = schema;
  const sensitive = sensitiveField || exclusions.length > 0;
  const ownNames = Object.keys(ownInitial), ownKeys = sensitive ? [] : ownNames;
  const layout = rules.kept === 'form' && form === 'scalar' && roots.length > exclusions.length
    ? rules.seed === 'slot-count' ? roots.length : [roots, exclusions]
    : ownKeys.length ? schema.own ?? ownKeys : null;
  return { T: table(routes), publication: JSON.stringify([routes, query, form, layout, sensitive ? savedPathVersion : null]),
    sensitiveField: sensitive, ownInitial, ownNames, ownKeys };
}
// `initial` declares session slots and `ownInitial` declares the slots each visit owns.
// Only the current rule uses the form to decide how values are kept.
export function world({ routes, form = 'expanded', rules = TODAY, initial = {}, schema = SCALAR_SCHEMA,
  ownInitial = schema.ownInitial, sensitiveField = schema.sensitiveField, privateSlots = [],
  tabFocus = true, autofocus = [], width = 899, modal = [], split = [], captureScroll = true }) {
  return {
    ...publicationFacts(routes, form, {...schema, ownInitial, sensitiveField}, rules), incoming: null,
    form, rules, initial, privateSlots,
    tabFocus, autofocus, width, modal, split, captureScroll,
    browser: { entries: [], at: -1, keys: 0, queue: [], active: null }, scopes: 0, s: null,
    screen: { focus: null, win: 0, own: {}, shared: {}, overlay: false, landing: null, waiting: null },
    log: [], reads: 0, turns: { delivered: 0, refused: 0 },
  };
}
const current = (w) => w.browser.entries[w.browser.at];
const note = (w, ...effect) => w.log.push(effect);
const byOwner = (w) => w.rules.kept === 'owner';
const scalarKept = (w) => !byOwner(w) && w.form === 'scalar';
const scalarInitial = (w) => ({ ...w.initial, ...w.ownInitial });
const publicKeys = (w, slots) => Object.keys(slots).filter((key) => !w.privateSlots.includes(key));

function readOwn(w, entry, id, from = id) {
  note(w, 'kept-read', entry.key, id, current(w).key);
  const row = entry.rec.kept?.[from];
  return row && typeof row === 'object' && !Array.isArray(row) ? clone(pick(row, w.ownKeys)) : {};
}

// Supply the entry when boot adopts its router or a traversal creates its destination.
function createOwn(w, visits, entry, from) {
  for (const { id, tab } of visits) {
    if (id in w.s.locals) continue;
    const initial = clone(w.ownInitial);
    if (entry && w.ownKeys.length) {
      const kept = readOwn(w, entry, id, from);
      if (w.rules.seed !== 'reset-inactive-tab' || tab === w.s.nav.tab) Object.assign(initial, kept);
    }
    w.s.locals[id] = initial;
  }
}

// ---- The browser's side: entries are its own, and a record is the entry's Navigation API state.
function pushState(w, url) {
  const b = w.browser;
  b.entries.length = ++b.at;
  b.entries.push({ key: 'k' + b.keys++, url, rec: null });
  note(w, 'push', url);
}
function replaceState(w, url) {
  current(w).url = url;
  note(w, 'replace', url);
}

// ---- Records. The session writes only the current entry, in `stamp` and in `capture`.
function keptSnapshot(w) {
  const { seed } = w.rules;
  const keys = seed === 'record-sensitive-kept' ? w.ownNames.slice(0, 1) : w.ownKeys;
  const visits = visitsOf(w.s.nav);
  const rows = (seed === 'omit-kept-visit' ? visits.slice(-1) : visits)
    .map(({ id }) => [id, pick(w.s.locals[id], keys)]);
  note(w, 'kept-copy', rows.length, rows.reduce((count, [, slots]) => count + Object.keys(slots).length, 0));
  return clone(Object.fromEntries(rows));
}

function stamp(w) {
  const s = w.s, e = current(w);
  if (byOwner(w) && pathAndQuery(e.url) !== topOf(s.nav).url) {
    s.unaligned = s.releasedAt = e.key;
    return;
  }
  if (w.rules.seed === 'wrong-stamp-tab' && s.nav.tab === 'other') {
    e.rec = { ...e.rec, scope: s.scope, router: clone(s.nav) };
    e.rec.router.tab = 'home';
    return;
  }
  const last = s.lastStamp;
  if (byOwner(w) && w.rules.seed !== 'copy-identical-kept' && last?.entry === e && last.nav === s.nav
    && e.rec?.scope === s.scope && e.rec.router === last.router && e.rec.kept === last.kept
    && !s.keptDirty && !s.releasedAt) return;
  const foreign = s.foreign === e.key || (e.rec?.publication && e.rec.publication !== s.publication);
  const previous = w.rules.adopt === 'checked' && foreign ? null : e.rec;
  e.rec = { ...previous, scope: s.scope, publication: s.publication, router: clone(s.nav) };
  delete e.rec.visitState;
  s.foreign = null;
  s.releasedAt = null;
  if (byOwner(w)) {
    if (w.ownKeys.length || w.rules.seed === 'record-sensitive-kept') {
      if (w.rules.seed === 'copy-kept-twice') keptSnapshot(w);
      e.rec.kept = keptSnapshot(w);
    } else delete e.rec.kept;
    s.lastStamp = { entry: e, nav: s.nav, router: e.rec.router, kept: e.rec.kept };
    s.keptDirty = false;
  } else if (scalarKept(w)) {
    e.rec.kept = clone(pick(s.slots, publicKeys(w, s.slots)));
    s.drafts.delete(topOf(s.nav).id);
  }
  const depth = {};
  for (const t of s.nav.tabs) t.stack.forEach((v, i) => { if ((s.depth[v.id] ?? i) !== i) s.shifted = true; depth[v.id] = i; });
  s.depth = depth;
  note(w, 'stamp', e.key);
  retire(w);
}
function capture(w) {
  const s = w.s, top = topOf(s.nav), e = current(w), f = w.screen.focus;
  if (!s.published || s.awaited || (byOwner(w) && pathAndQuery(e.url) !== top.url)) return;
  const before = e.rec;
  if (w.captureScroll && w.screen.waiting !== e.key) {
    e.rec = { ...e.rec, scroll: { visit: top.id, win: w.screen.win, own: w.screen.own[top.id] ?? 0, shared: { ...w.screen.shared } } };
    const list = splitList(w);
    if (list && list.id !== top.id && facts(w, list.id).shown)
      e.rec.scroll.list = [list.id, w.screen.own[list.id] ?? 0];
  }
  // A keyed path names the frame that owns it, so a recreated visit can take the record.
  if (f) e.rec = { ...e.rec, focus: { key: f.key, pane: f.pane, visit: top.id } };
  if (e.rec !== before) {
    if (w.rules.seed !== 'retain-legacy-capture') delete e.rec.visitState;
    if (byOwner(w) && !w.ownKeys.length) delete e.rec.kept;
  }
  const leaked = { 'capture-private-kept': 'secret', 'capture-derived-kept': 'derived' }[w.rules.seed];
  if (leaked) e.rec.focus = { ...e.rec.focus, key: s.locals[top.id][leaked] };
  note(w, 'capture', e.key);
}
// A visit's page state ends with the first stamped router value that omits the visit (I4).
function retire(w) {
  const s = w.s, alive = new Set(visitsOf(s.nav).map((v) => v.id));
  const gone = s.live.filter((id) => !alive.has(id));
  for (const id of gone) { delete s.locals[id]; delete w.screen.own[id]; }
  if (w.screen.landing && !alive.has(w.screen.landing.visit)) w.screen.landing = null;
  s.live = [...alive];
  if (gone.length) note(w, 'retire', gone);
}

// ---- A document starts on the current entry: a cold open, a reload, or a return after eviction.
function boot(w) {
  if (w.incoming) {
    Object.assign(w, w.incoming);
    w.incoming = null;
  }
  const e = current(w), foreign = w.rules.adopt === 'checked' && e.rec && (!e.rec.scope || e.rec.publication !== w.publication);
  const rec = foreign ? {} : e.rec ?? {};
  const scalar = scalarKept(w);
  const s = w.s = { publication: w.publication, foreign: foreign ? e.key : null,
    scope: rec.scope ?? 's' + w.scopes++, nav: EMPTY, published: null, awaited: null, requests: new Map(),
    drafts: scalar ? new Map() : null, live: [], slots: scalar ? clone(scalarInitial(w)) : null,
    root: scalar ? null : clone(w.initial), locals: {}, left: {}, depth: {}, refused: null };
  w.browser.active = null;
  w.browser.queue.length = 0;
  w.screen = { ...w.screen, focus: null, own: {}, shared: {}, overlay: false, landing: null, waiting: null };
  let next = 0;
  if (rec.scope && w.rules.ids === 'scope') for (const { rec: saved } of w.browser.entries) {
    if (saved?.scope === s.scope) next = Math.max(next, saved.router?.next ?? 0);
  }
  let adopted;
  try {
    const destination = w.T.match(pathAndQuery(e.url));
    adopted = rec.router && topOf(rec.router)?.url === destination.url;
    if (adopted) {
      s.nav = clone(rec.router);
      s.nav.next = Math.max(s.nav.next, next);
    } else s.nav = move(w.T, { ...EMPTY, next }, 'open', destination.url, destination);
  } catch (error) { s.refused = error.message; return; }
  if (byOwner(w) && adopted && w.ownNames.length) createOwn(w, visitsOf(s.nav), e);
  if (scalar && rec.kept) s.slots = readScalar(w, rec.kept);
  note(w, 'boot', e.key);
  commit(w, false);
  // Declared scrollers return from the record; the window and focus are the browser's.
  if (rec.scroll) placeScroll(w, rec.scroll);
}

// ---- One app turn: the body changes the draft, and an accepted draft is published at once.
function turn(w, body, traversing = false) {
  w.turns.delivered++;
  const s = w.s, saved = { nav: s.nav, keptDirty: s.keptDirty, ...clone({ slots: s.slots, root: s.root, locals: s.locals }) };
  try {
    body();
    if (s.nav.next < saved.nav.next) s.nav = { ...s.nav, next:saved.nav.next };
    if (scalarKept(w)) keptForTop(w, traversing);
    commit(w, traversing);
    return true;
  } catch (error) {
    if (!error.refusal) throw error;
    Object.assign(s, saved);
    w.turns.refused++;
    note(w, 'refused', error.message);
    return false;
  }
}

function readScalar(w, slots) {
  const initial = scalarInitial(w);
  return clone(slots ? { ...pick(initial, w.privateSlots), ...pick(slots, publicKeys(w, slots)) } : initial);
}

// The scalar form looks for the top visit's latest values, even in an entry ahead.
function keptForTop(w, traversing) {
  const s = w.s, old = s.published && stackOf(s.published), top = topOf(s.nav);
  if (!old || traversing || top.id === old.at(-1).id) return;
  const latest = stackOf(s.nav).length < old.length
    ? w.browser.entries.findLast((entry) => recordsVisit(w, entry, top)) : null;
  s.slots = clone(s.drafts.get(top.id) ?? readScalar(w, latest?.rec.kept));
}

// The entry an app pop returns to: the nearest earlier entry of this scope at the visit's URL that
// was stamped with the visit on top.
const recordsVisit = (w, e, visit) => e.rec?.scope === w.s.scope && topOf(e.rec.router)?.id === visit.id;
function targetOf(w, top) {
  const b = w.browser;
  return b.entries.findLast((e, i) => i < b.at && pathAndQuery(e.url) === top.url && recordsVisit(w, e, top));
}

// ---- Publication of an accepted turn's navigation into session history.
function commit(w, traversing) {
  const s = w.s, pub = s.published, nav = s.nav;
  if (nav !== pub && w.ownNames.length && !scalarKept(w)) createOwn(w, visitsOf(nav));
  const old = pub ? stackOf(pub) : [], now = stackOf(nav), top = now.at(-1), prev = old.at(-1);
  if (byOwner(w) && w.rules.seed === 'change-live-kept' && prev?.id === top.id && w.ownKeys.length)
    writeSlot(w, w.ownKeys[0], 'changed without a write');
  const tabChanged = pub?.tab !== nav.tab;
  const changed = tabChanged || prev?.id !== top.id || prev?.url !== top.url;
  const popped = pub && !tabChanged && now.length < old.length;
  if (pub && prev !== undefined && prev.id !== top.id && (traversing === true || popped)) w.screen.focus = null;
  const target = popped && !traversing && changed && (s.awaited || targetOf(w, top));
  const replaces = prev !== top && prev?.id === top.id;
  if (target || (s.awaited && !traversing && !changed && !replaces)) {
    if (scalarKept(w)) s.drafts.set(top.id, readScalar(w, s.slots));
    if (!s.awaited) request(w, target, splitList(w, pub));
  } else {
    if ((changed || (s.awaited && replaces)) && ((pub && !traversing) || pathAndQuery(current(w).url) !== top.url)) {
      const grew = now.length > old.length && old.every((v, i) => v.id === now[i].id);
      const splitPush = w.split?.length > 0 && s.splitPush && now.length > 1 && now.length === old.length && prev?.id !== top.id;
      if (pub && !traversing && (tabChanged || grew || splitPush)) pushState(w, top.url); else {
        const hash = current(w).url.indexOf('#');
        replaceState(w, top.url + (!pub && hash !== -1 ? current(w).url.slice(hash) : ''));
      }
      s.unaligned = null;
    }
    s.awaited = null;
    stamp(w);
  }
  if (pub && changed && !traversing && !target) freshScroll(w, tabChanged, top);
  const moved = prev && (prev.id !== top.id || prev.url.split('?')[0] !== top.url.split('?')[0]);
  const lands = w.tabFocus ? !tabChanged && now.length >= old.length && moved : tabChanged || (now.length >= old.length && moved);
  if (pub && changed && traversing !== true && lands) w.screen.landing = { visit: top.id, key: current(w).key };
  if (!target) s.left[nav.tab] = top.id;
  s.published = nav;
}

// ---- Receipts. At most one request belongs to the session.
function request(w, entry, list) {
  const b = w.browser, s = w.s;
  const ticket = { key: entry.key, source: current(w).key, visit: topOf(s.nav), list };
  s.sealed = [ticket.source, JSON.stringify(current(w).rec)];
  b.queue.push(ticket);
  b.active = s.awaited = ticket;
  s.requests.set(ticket.key, ticket);
  note(w, 'traverseTo', ticket.key);
}
function follow(w) {
  const s = w.s, e = current(w);
  const list = splitList(w);
  const rec = w.rules.adopt === 'checked' && e.rec?.publication !== s.publication ? {} : e.rec ?? {};
  if (s.awaited) forget(s, s.awaited);
  s.awaited = null;
  if (w.rules.supersession === 'write') s.requests.clear();
  s.unaligned = null;
  turn(w, () => {
    let nav = s.nav;
    if (rec.router?.tab && nav.tabs.some((t) => t.name === rec.router.tab)) nav = { ...nav, tab: rec.router.tab };
    const id = rec.router && topOf(rec.router)?.id, url = pathAndQuery(e.url);
    const index = stackOf(nav).findLastIndex((v) => v.id === id && v.url === url);
    if (byOwner(w) && w.rules.seed === 'read-live-kept' && index >= 0 && w.ownKeys.length)
      readOwn(w, e, id);
    s.nav = index >= 0
      ? { ...nav, tabs: nav.tabs.map((t) => (t.name === nav.tab ? { name: t.name, stack: t.stack.slice(0, index + 1) } : t)) }
      : fallback(w, nav, e);
    if (scalarKept(w)) s.slots = clone(s.drafts.get(topOf(s.nav).id) ?? readScalar(w, rec.kept));
  }, true);
  restore(w, rec, list);
}
function restore(w, rec, list) {
  restoreFocus(w, rec);
  placeScroll(w, rec.scroll ?? { visit: topOf(w.s.nav).id, win: 0, own: 0, shared: {} }, list);
}
function settle(w, refused) {
  const s = w.s, e = current(w), top = topOf(s.nav);
  const list = s.awaited?.list;
  if (s.awaited) forget(s, s.awaited);
  s.awaited = null;
  s.unaligned = null;
  let saved = e.rec;
  if (pathAndQuery(e.url) !== top.url || !saved?.router || topOf(saved.router).id !== top.id) {
    const target = targetOf(w, top);
    if (target && target.key !== refused?.key) { request(w, target, list); return; }
    saved = target?.rec;
  }
  if (pathAndQuery(e.url) !== top.url) {
    if (w.browser.failReplace && refused) { follow(w); return; }
    replaceState(w, top.url);
    e.rec = saved;
  }
  stamp(w);
  s.left[s.nav.tab] = top.id;
  restore(w, saved ?? {}, list);
}
function wake(w) {
  const pending = w.s.awaited;
  if (!pending || w.browser.active) return;
  if (current(w).key === pending.key) settle(w);
  else follow(w);
}

// An entry whose visit is no longer live is resolved by its URL. `go` pops to a live visit at that
// URL, selects another tab that shows it, or pushes a fresh visit. Two rules refuse some of its
// pops (LLP 1172.007.000 D2):
//   redo  the selected stack is, visit for visit, the stack recorded beneath the entry's top: the
//         very stack the entry's push was made on, so arriving pushes again
//   same  a visit pushed for an entry takes the id the entry recorded, so the entry's visit is one
//         visit however often it is recreated; a live visit the record lists beneath its top, at
//         its present address, is then another visit and never the one returned to
function fallback(w, nav, e) {
  const rec = e.rec ?? {}, stack = stackOf(nav), rule = w.rules.fallback;
  const url = pathAndQuery(e.url);
  const saved = rec.scope === w.s.scope && rec.router ? stackOf(rec.router) : [];
  const recorded = saved.at(-1);
  const id = recorded?.url === url ? recorded.id : undefined;
  const go = () => {
    const out = move(w.T, nav, 'go', url), top = topOf(out);
    if (id !== undefined && top.id >= nav.next && byOwner(w) && w.ownKeys.length &&
        w.rules.seed !== 'omit-fresh-arrival-kept') createOwn(w, [top], e, id);
    return out;
  };
  if (rule === 'go' || id === undefined) return go();
  const absent = () => !visitsOf(nav).some((v) => v.id === id);
  // The visit pushed for this entry takes the id the entry recorded.
  const mint = () => {
    const out = move(w.T, nav, 'mint', url);
    topOf(out).id = id;
    out.next = Math.max(nav.next, id + 1);
    if (byOwner(w) && w.ownNames.length) createOwn(w, [topOf(out)], e);
    return out;
  };
  if (rule === 'redo') {
    if (w.split?.length > 0 && saved.length === stack.length && stack.length > 1 && absent()) {
      const prefixMatches = stack.slice(0, -1).every((visit, index) => {
        w.reads++;
        return saved[index]?.id === visit.id && saved[index].url === visit.url;
      });
      if (prefixMatches) {
        const d = w.T.match(url);
        const out = { tab: nav.tab, tabs: nav.tabs.map((t) => ({ name: t.name, stack: [...t.stack] })), next: Math.max(nav.next, id + 1) };
        const tab = out.tabs.find((t) => t.name === out.tab);
        tab.stack[tab.stack.length - 1] = { id, route: d.route.name, url: d.url, tab: out.tab };
        if (byOwner(w) && w.ownNames.length) createOwn(w, [topOf(out)], e);
        return out;
      }
    }
    if (saved.length !== stack.length + 1) return go();
    const matches = stack.every((visit, index) => {
      w.reads++;
      return saved[index]?.id === visit.id && saved[index].url === visit.url;
    });
    return matches && absent() ? mint() : go();
  }
  if (!absent()) return go();
  const at = stack.findLastIndex((v) => v.url === url);
  if (at < 0) return mint();
  // A visit keeps its depth (I3), so the record is read at one row.
  w.reads++;
  return at < stack.length - 1 && at < saved.length - 1 && saved[at]?.id === stack[at].id ? mint() : go();
}

// ---- The three facts a covered pane's readers need (LLP 1172.007.000 §5).
export const SPLIT_MINIMUM_PX = 900;
const wide = w => w.width >= SPLIT_MINIMUM_PX;
function splitList(w, nav = w.s.nav) {
  const root = stackOf(nav)[0];
  return wide(w) && root && w.split?.includes(root.route) ? root : null;
}
export function facts(w, id) {
  const stack = stackOf(w.s.nav), at = stack.findIndex((v) => v.id === id);
  const top = at >= 0 && at === stack.length - 1;
  const list = at === 0 && (splitList(w) || wide(w) && w.rules.seed === 'split-inferred');
  const shown = top || (Boolean(list) && w.rules.seed !== 'split-stays-covered');
  const blocked = at >= 0 && stack.slice(at + 1).some((v) => w.modal.includes(v.route));
  return { top: w.rules.seed === 'split-top-follows-shown' ? shown : top, shown,
    interactive: shown && (!blocked || w.rules.seed === 'split-modal-gestures') };
}

// ---- Focus.
function restoreFocus(w, rec) {
  const top = topOf(w.s.nav), f = rec.focus;
  const heading = { pane: (w.rules.seed === 'split-fallback-list' ? splitList(w) : null)?.id ?? top.id, key: 'heading' };
  if (!f) { w.screen.focus = heading; return note(w, 'focus', 'heading'); }
  // Only a control inside the recorded visit's own frame follows the visit to its recreation.
  const pane = f.pane === f.visit ? top.id : f.pane;
  const reachable = pane === null || (visitsOf(w.s.nav).some((v) => v.id === pane) && facts(w, pane).interactive);
  w.screen.focus = reachable ? { pane, key: f.key } : heading;
  note(w, 'focus', w.screen.focus.key);
}
// A landing waits a frame, so a destination's autofocus and a newer navigation both win.
function frame(w) {
  const landing = w.screen.landing, f = w.screen.focus;
  w.screen.landing = null;
  if (!landing || topOf(w.s.nav).id !== landing.visit || current(w).key !== landing.key || w.screen.overlay) return;
  if (w.autofocus.includes(topOf(w.s.nav).route)) { w.screen.focus = { pane: landing.visit, key: 'autofocus' }; return; }
  // Focus inside a pane that is no longer the top is stranded, shown or not (LLP 1172.015 E11).
  const stranded = !f || (f.pane !== null && !facts(w, f.pane).top);
  if (!stranded) return;
  w.screen.focus = { pane: landing.visit, key: 'heading' };
  note(w, 'land', landing.visit);
}

// ---- Scroll. A position belongs to a visit and a scroller; the window is the selected visit's.
function freshScroll(w, tabChanged, top) {
  const s = w.s, sc = w.screen, returning = tabChanged && s.left[s.nav.tab] === top.id;
  if (w.rules.tabReturn === 'visit') {
    const from = s.published && topOf(s.published);
    if (from) s.snap = { ...s.snap, [from.id]: { win: sc.win, shared: { ...sc.shared } } };
    const kept = returning ? s.snap?.[top.id] : null;
    sc.win = kept?.win ?? 0;
    for (const name of Object.keys(sc.shared)) sc.shared[name] = kept?.shared[name] ?? 0;
  } else {
    sc.win = 0;
    for (const name of Object.keys(sc.shared)) sc.shared[name] = 0;
  }
  // A scroller the returning visit has owned since it was last selected keeps its live position.
  if (!returning) sc.own[top.id] = 0;
  sc.waiting = null;
}
function placeScroll(w, saved, previousList) {
  const sc = w.screen, top = topOf(w.s.nav);
  const list = splitList(w);
  const retained = list && previousList?.id === list.id && w.rules.seed !== 'split-forget-position';
  sc.win = saved.win;
  if (!retained || list.id !== top.id) sc.own[top.id] = saved.own;
  if (list && !retained && list.id !== top.id)
    sc.own[list.id] = saved.list?.[0] === list.id ? saved.list[1] : 0;
  for (const name of Object.keys(sc.shared)) sc.shared[name] = saved.shared[name] ?? 0;
  sc.waiting = null;
}

// The driver can lose, reorder, repeat or deliver a refused request.
function confirm(w, index = 0, mode) {
  const b = w.browser, ticket = b.queue[index];
  if (!ticket) return;
  if (mode !== 'duplicate') b.queue.splice(index, 1);
  if (ticket === b.active) b.active = null;
  const at = b.entries.findIndex((e) => e.key === ticket.key);
  if (at < 0) { reject(w, ticket); return; }
  if (at === b.at) return;
  const from = current(w).key;
  b.at = at;
  if (mode === 'lost') return;
  receive(w, from, w.rules.seed === 'receipt-by-ticket' ? ticket : undefined);
}
function forget(s, ticket) {
  if (s.requests.get(ticket.key) === ticket) s.requests.delete(ticket.key);
}
function receive(w, from, seedTicket) {
  const s = w.s, ticket = seedTicket ?? s.requests.get(current(w).key);
  if (ticket) forget(s, ticket);
  if (ticket && ticket === s.awaited) settle(w);
  else if (ticket) {
    const top = topOf(s.nav);
    if (w.rules.supersession === 'stamp') s.unaligned = current(w).key;
    else if (pathAndQuery(current(w).url) !== top.url) {
      if (visitsOf(s.nav).includes(ticket.visit)) pushState(w, top.url);
      else {
        replaceState(w, top.url);
        current(w).rec = null;
      }
      stamp(w);
      if (w.screen.landing?.key === from) w.screen.landing.key = current(w).key;
      return;
    }
    stamp(w);
    restore(w, current(w).rec);
  } else follow(w);
}
function reject(w, ticket) {
  if (ticket === w.browser.active) w.browser.active = null;
  forget(w.s, ticket);
  if (ticket !== w.s.awaited || w.browser.active) return;
  if (current(w).key === ticket.source) settle(w, ticket);
  else wake(w);
}

// ---- Events.
const VERBS = ['push', 'replace', 'go', 'open', 'select', 'back'];
function slotsFor(w, key) {
  if (scalarKept(w)) return w.s.slots;
  return Object.hasOwn(w.ownInitial, key) ? w.s.locals[topOf(w.s.nav).id] : w.s.root;
}

function writeSlot(w, key, value, slots = slotsFor(w, key)) {
  if (byOwner(w) && w.ownKeys.includes(key) && !isDeepStrictEqual(slots[key], value)) w.s.keptDirty = true;
  slots[key] = value;
}

export function apply(w, [kind, a, b]) {
  const s = w.s, b0 = w.browser;
  if (kind === 'cold') { // A new document at a URL: a typed address, a shared link, a new tab.
    if (s) capture(w);
    b0.entries.length = ++b0.at;
    b0.entries.push({ key: 'k' + b0.keys++, url: a, rec: b ?? null });
    boot(w);
  } else if (VERBS.includes(kind)) {
    wake(w);
    capture(w);
    const held = b0.queue.length;
    const accepted = turn(w, () => {
      s.splitPush = kind === 'open';
      s.nav = move(w.T, s.nav, kind, a);
    });
    s.splitPush = false;
    if (b === 'reject' && b0.queue.length > held) reject(w, b0.queue.pop());
    else if (accepted && !b && !held) while (b0.queue.length) confirm(w);
  } else if (kind === 'save-root' || kind === 'save-a') {
    s[kind] = s.nav;
  } else if (kind === 'saved-push' || kind === 'restore-a') {
    capture(w);
    turn(w, () => {
      const root = s['save-root'];
      const next = w.rules.seed === 'stale-router-counter' ? root.next : Math.max(root.next,s.nav.next);
      s.nav = kind === 'saved-push' ? move(w.T, { ...root, next }, 'push', a) : s['save-a'];
    });
  } else if (kind === 'confirm') {
    confirm(w, a, b);
  } else if (kind === 'reject') {
    const index = a ?? 0, ticket = b === 'late' ? b0.queue[index] : b0.queue.splice(index, 1)[0];
    if (ticket) reject(w, ticket);
  } else if (kind === 'repeat') {
    // No new entry became current.
  } else if (kind === 'lost') {
    if (a === 'receipt') confirm(w, 0, 'lost'); else b0.active = null;
  } else if (kind === 'replace-fails') b0.failReplace = a;
  else if (kind === 'host-state') {
    const entry = current(w);
    entry.rec = a === 'foreign' ? {...entry.rec,scope:'foreign',kept:{count:42}} : {host:true};
    wake(w);
  } else if (kind === 'legacy-entry') {
    const entry = current(w);
    entry.rec = clone({...entry.rec, ...a});
  } else if (kind === 'link') { // A routed link: the browser makes the entry, then the session follows.
    capture(w);
    const hash = a.indexOf('#'), path = pathAndQuery(a);
    pushState(w, w.T.match(path).url + (hash < 0 ? '' : a.slice(hash)));
    turn(w, () => { s.nav = move(w.T, s.nav, 'go', path); }, 'link');
    if (hash >= 0) note(w, 'fragment', a.slice(hash + 1));
  } else if (kind === 'traverse') { // Toolbar Back and Forward, and history.go(n).
    if (!b0.entries[b0.at + a]) return w;
    capture(w);
    const from = current(w).key;
    b0.at += a;
    // `new`: the document was discarded meanwhile, so the destination starts one.
    if (b === 'new') boot(w);
    else {
      b0.active = null;
      receive(w, from);
    }
  } else if (kind === 'publish') {
    if (w.rules.seed !== 'stale-publication-keys')
      w.incoming = publicationFacts(a, w.form, b ?? SCALAR_SCHEMA, w.rules);
  } else if (kind === 'entry-next') {
    const {router} = current(w).rec;
    const later = w.browser.entries.slice(b0.at + 1).some(entry => entry.rec?.router?.next > a);
    if (a <= topOf(router).id || !later) throw Error('The current counter must be below a surviving Forward counter');
    router.next = a;
  } else if (kind === 'reload') {
    capture(w);
    boot(w);
  } else if (kind === 'away') { // Another document takes the tab.
    capture(w);
  } else if (kind === 'return') { // 'cache': the frozen document resumes. 'evicted': a new one starts.
    if (a === 'evicted') boot(w);
    else {
      if (s.awaited) s.unaligned = s.releasedAt = current(w).key;
      b0.active = s.awaited = null;
      s.requests.clear();
    }
  } else if (kind === 'set') { // An ordinary turn that writes a root slot.
    wake(w);
    turn(w, () => writeSlot(w, a, b));
  } else if (kind === 'bump' || kind === 'idle') { // An ordinary turn that counts in a root slot.
    wake(w);
    turn(w, () => { if (kind === 'bump') writeSlot(w, 'count', (slotsFor(w, 'count').count ?? 0) + 1); });
  } else if (kind === 'draft') {
    wake(w);
    turn(w, () => {
      if (b !== undefined) throw refusal('draft needs the owning visit frame');
      writeSlot(w, 'draft', a, s.locals[topOf(s.nav).id] ??= {});
    });
  } else if (kind === 'focus-bump') { w.screen.focus = { pane: null, key: 'bump' };
  } else if (kind === 'focus') { w.screen.focus = a === 'body' ? null : { pane: a === 'top' ? topOf(s.nav).id : a, key: b };
  } else if (kind === 'scroll') {
    if (a === 'window') w.screen.win = b;
    else if (a === 'own') w.screen.own[topOf(s.nav).id] = b;
    else if (typeof a !== 'number') w.screen.shared[a] = b;
    else if (facts(w, a).interactive) w.screen.own[a] = b;
  } else if (kind === 'width') {
    w.width = a;
    if (w.rules.seed === 'split-width-stamp') current(w).rec.width = a;
  } else if (kind === 'overlay') { w.screen.overlay = a;
  } else if (kind === 'frame') { frame(w);
  } else if (kind === 'edit-ancestor') {
    const stack = stackOf(current(w).rec.router);
    if (a === 'missing') delete stack[0]; else stack[0] = null;
  } else if (kind === 'edit-top-id') {
    topOf(current(w).rec.router).id = a;
  } else if (kind === 'edit-address') { current(w).url = a;
  } else if (kind === 'edit') { a(w); // A check rewrites the world: a foreign record, a new release.
  } else throw Error('unknown event ' + kind);
  return w;
}
export const run = (w, events) => events.reduce(apply, w);

// ---- What a check reads.
export function see(w) {
  const s = w.s, b = w.browser, top = topOf(s.nav);
  const own = s.locals[top.id];
  return {
    url: current(w).url, at: b.at, entries: b.entries.map((e) => e.url),
    tab: s.nav.tab, stack: stackOf(s.nav).map((v) => v.url), ids: stackOf(s.nav).map((v) => v.id),
    slots: scalarKept(w) ? s.slots : { ...s.root, ...pick(own, w.ownNames) }, own: own?.draft,
  };
}

// The invariants that hold after every settled event (LLP 1172.007.000 §3). Each returns nothing
// or the sentence it breaks.
export function broken(w) {
  const s = w.s, e = current(w);
  if (!s || s.refused) return null;
  const top = topOf(s.nav), ids = visitsOf(s.nav).map((v) => v.id);
  if (new Set(ids).size !== ids.length || ids.some((id) => id >= s.nav.next)) return 'I1: a visit id is minted once';
  if (s.nav.tabs.some((t) => t.stack.length === 0)) return 'I2: every tab keeps its root';
  if (s.shifted) return 'I3: a visit keeps its depth';
  if (s.awaited) {
    const [key, rec] = s.sealed;
    return key === e.key && rec !== JSON.stringify({ ...JSON.parse(rec), ...pick(e.rec, ['scope', 'router', 'kept']) })
      ? 'I15: no stamp while a pop is awaited' : null;
  }
  if (pathAndQuery(e.url) !== top.url && s.unaligned !== e.key) return 'I6: the address is the top visit';
  if (s.releasedAt === e.key) return null;
  if (e.rec?.scope !== s.scope) return 'I7: the current entry is the session\'s';
  if (JSON.stringify(e.rec.router) !== JSON.stringify(s.nav)) return 'I7: the current entry records the router';
  const held = [...Object.keys(s.locals), ...Object.keys(w.screen.own), ...(w.screen.landing ? [w.screen.landing.visit] : [])];
  if (held.some((id) => !ids.includes(Number(id)))) return 'I4: a retired visit keeps nothing';
  return null;
}
