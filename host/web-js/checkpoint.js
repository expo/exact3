import { viewChildren, inertAncestor } from './navigation.js';
import { carryRouter, clock, conforms, data, launchLocation, res, sig } from './rt.js';
import { offerAll, restartAutofocus } from './focus.js';

// A render's checkpoint answers (LLP 1048.000 D6), as
// `exact_web::document::checkpoint` writes them: JSON text, one
// `[name, source, [args…], value]` per answer the document used, each value
// typed as `push_value` (host/web/src/page.rs) spells it — a list an array,
// a record `{"r":[…]}`, `none` `{}`, `some(v)` `{"s":v}`, unit `null`.
function encode(v, t) {
  if (t === 'n') return Object.is(v, -0) ? '-0' : Number.isFinite(v) ? JSON.stringify(v) : `{"n":"${v}"}`;
  if (t === 'b') return v ? 'true' : 'false';
  if (t === 's') return JSON.stringify(v);
  if (t === 'u') return 'null';
  if (Array.isArray(t) && t[0] === '?') return v == null ? '{}' : `{"s":${encode(v, t[1])}}`;
  if (Array.isArray(t)) return `[${v.map(x => encode(x, t[1])).join(',')}]`;
  return `{"r":[${Object.keys(t).map((k, i) => encode(v[i], t[k])).join(',')}]}`;
}
/** The page's checkpoint answers as JSON text (`answers`), with the indices in them of those the reader's page shows
 * and asks again (`open`) and of those that read the store (`readers`).
 * `resources` are the plan's declared resources in plan order, as `types` are, and a list writes each element's answer
 * in the list's order. */
export function answers(resources, types, sourceTypes) {
  const out = [], open = [], readers = [];
  const write = (r, type) => {
    // Leave out an answer not yet given, and a runner's own source (the date, the viewport), which is the reader's
    // device: the runtime asks it again, as `Runner::document_checkpoint` leaves it out
    if (r.settled === undefined || r.owned) {
      return;
    }
    const params = sourceTypes[r.source]?.[0] ?? [];
    // List in `open`, for the reader's page to ask again, an answer whose work goes on past the render: a ticket kept
    // (an open stream, rt.js `land`, or a request still pending; one not yet sent leaves the page to `revalidate`), a
    // watch, or a source refused storage (ts-data.js `refuseInRender`); a watch and a refusal by the resource's name,
    // which a list's elements share
    if (r.ticket || data.watchedInRender?.has(r.name) || data.refusedInRender?.has(r.name)) {
      open.push(out.length);
    }
    if (r.store) {
      readers.push(out.length);
    }
    out.push(`[${JSON.stringify(r.name)},${JSON.stringify(r.source)},[${r.settled.map((a, k) => encode(a, params[k] ?? 's')).join(',')}],${encode(r.value, type)}]`);
  };
  // Leave out an answer that can be one account's (emit.rs marks it `account`), a list's elements with it, as
  // `Runner::document_checkpoint` does
  resources.forEach(({ r }, i) => r.account || (r.each ? r.members().forEach(element => write(element, types[i][1])) : write(r, types[i])));
  return { answers: `[${out.join(',')}]`, open, readers };
}

// The JS dev loop's checkpoint handoff. Its separate MIME type keeps rt.js's
// rendered-document checkpoint — including an agent drive's zero clock —
// unchanged. Answers here are validated by source and full result type;
// slots and focus are development-only fields.
let Dev;
const decode = v => v === null || typeof v !== 'object' ? v : Array.isArray(v) ? v.map(decode) : '$exactNumber' in v ? Number(v.$exactNumber) : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, decode(x)]));
const shape = (a, b) => JSON.stringify(a) === JSON.stringify(b);
function dev() {
  if (Dev !== undefined) return Dev;
  const el = typeof document === 'object' && document.querySelector('script[type="application/vnd.exact.dev-checkpoint"]');
  if (!el) return Dev = null;
  Dev = JSON.parse(el.textContent);
  clock.now = Number.isFinite(Dev.time) ? Dev.time : 0;
  return Dev;
}

/** A root slot carried by authored name and full declared shape. */
export function devSignal(name, initial, type, declared, router = false) {
  // The launch locale must reach newly added initializers before language().
  const cp = dev(), kept = name === '#locale' ? null : cp?.slots?.find(s => s[0] === name);
  const carry = kept && (router || shape(kept[1], declared));
  const value = carry ? (router ? carryRouter(decode(kept[2]), launchLocation()) : decode(kept[2])) : initial;
  const label = type === "s" ? name : undefined;
  let out;
  try {
    out = sig(value, type, label);
  } catch (error) {
    if (!carry || router) throw error;
    out = sig(initial, type, label);
  }
  out.n.devName = name; out.n.devType = declared;
  if (name.includes('@')) { Panels.live.add(out); Panels.used.add(name); }
  return out;
}
/** A tab panel's state, `slot@panel`, made when the panel is built (emit's `owned`; LLP 1075.003 §9.14): the capture
 * (dev.mjs) takes each live one, and what the last reload carried for a panel not built since. */
const Panels = globalThis.__exactDevPanels = { live: new Set(), used: new Set(), left: () => (dev()?.slots ?? []).filter(s => s[0].includes('@') && !Panels.used.has(s[0])) };

/** A settled resource carried only for the same source, arguments and type, and never one that can be one account's
 * (`account`, emit.rs), whatever its arguments. */
export function devResource(name, source, args, initial, initialArgs, type, placeholder, declared, elseRow = false, account = false) {
  const cp = dev(), kept = account || cp?.carryAnswers === false ? null : cp?.answers?.find(a => a[0] === name && a[1] === source && shape(a[4], declared));
  const value = kept ? decode(kept[3]) : undefined;
  const carried = kept && (!type || conforms(value, type));
  const out = res(name, source, args, carried ? value : initial, carried ? decode(kept[2]) : initialArgs, type, placeholder, !!carried || elseRow);
  out.r.devType = declared; if (carried && kept[5]) out.r.store = true; return out;
}

/** Suppress boot autofocus during a carried restart, then restore by the
 * old tree path and kernel node type exactly as the wasm page does. */
export function prepareDev() {
  const cp = dev();
  if (!cp) return () => {};
  restartAutofocus();
  const focus = HTMLElement.prototype.focus;
  HTMLElement.prototype.focus = function () {};
  return () => {
    HTMLElement.prototype.focus = focus;
    offerAll(); // nothing it rebuilt takes the focus later (focus.js)
    if (!cp.focus) return;
    // A virtualized row wrapper is a logical View in the wasm tree even
    // though it is host-created and has no plan-node carry attribute.
    const children = e => viewChildren(e).filter(x => x.hasAttribute('data-carry-type') || x.hasAttribute('data-listitemkey'));
    let el = document.getElementById('exact-root');
    for (const at of cp.focus.path) el = children(el)[at];
    if (el?.getAttribute('data-carry-type') === cp.focus.type && el.getClientRects().length && !el.matches(':disabled') && !inertAncestor(el)) focus.call(el, { preventScroll: true });
  };
}
