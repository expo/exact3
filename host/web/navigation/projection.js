// DOM projection, bar marking, title, and sheet helpers retained after retiring
// the legacy duplicate web router (LLP 1210.004 D2).
import { viewChildren, unwrapListItem } from "./lists.js";
import { fold, launched } from "./environment.js";

const AGENT_ADMITTED = true;
const routesIn = (node) => viewChildren(node).filter((r) => r.hasAttribute("navigationKey") && !r.hasAttribute("data-exiting"));

export const liveById = (id, root = document) => {
  const el = document.getElementById(id), live = (n) => !n.closest("[data-exiting]");
  return !el ? null : live(el) && root.contains(el) ? el : [...root.querySelectorAll("[id]")].find((n) => n.id === id && live(n)) ?? null;
};

const leavingSheets = new Set();
export function sheetLeaves(el) {
  if (typeof matchMedia !== "function" || typeof HTMLTextAreaElement !== "function" || el.nodeType !== 1 || el.getAttribute("navigationPresentation") !== "modal" || el.hasAttribute("data-exiting") || !el.isConnected || el.querySelector("audio, video, dialog[open], :popover-open") || "createValueRange" in HTMLTextAreaElement.prototype && el.querySelector("textarea[data-decorations]") || getComputedStyle(el).position !== "fixed" || matchMedia("(prefers-reduced-motion: reduce)").matches) {
    return false;
  }
  if (el.parentElement?.hasAttribute("data-exact-list-item")) unwrapListItem(el.parentElement);
  if (el.contains(document.activeElement)) document.activeElement.blur();
  const top = getComputedStyle(el).top;
  el.setAttribute("navigationKey", "");
  el.setAttribute("data-exiting", "");
  el.setAttribute("aria-hidden", "true");
  el.inert = true;
  const now = getComputedStyle(el), from = now.translate === "none" ? "0 0" : now.translate;
  Object.assign(el.style, { transition: "none", pointerEvents: "none" });
  el.style.setProperty("top", top, "important");
  const slide = el.animate([{ translate: from }, { translate: "0 100vh" }], { duration: 400, easing: "cubic-bezier(.32, .72, 0, 1)" });
  const done = () => { leavingSheets.delete(slide); el.remove(); };
  leavingSheets.add(slide);
  slide.finished.then(done, done);
  return true;
}

const tabsOf = (nav) => {
  const all = [...nav?.getElementsByTagName("*") ?? []];
  const owns = (el) => {
    for (let p = el.parentElement; p; p = p.parentElement) if (p.hasAttribute("navigationKey")) return p === nav;
    return false;
  };
  for (const list of all.filter((el) => el.getAttribute("role") === "tablist" && owns(el))) {
    const panels = viewChildren(list)
      .filter((tab) => tab.getAttribute("role") === "tab" && tab.hasAttribute("aria-controls"))
      .map((tab) => all.find((panel) => panel.getAttribute("id") === tab.getAttribute("aria-controls")))
      .filter((panel) => panel?.getAttribute("role") === "tabpanel" && owns(panel));
    if (panels.length) return [list, panels];
  }
  return [null, []];
};
export const panelsOf = (nav) => tabsOf(nav)[1];
const stacksOf = (nav) => {
  const panels = panelsOf(nav);
  return panels.length ? panels.map(routesIn) : [nav ? routesIn(nav) : []];
};

const WIDE_WIDTH = 900, WIDE = `(min-width: ${WIDE_WIDTH}px)`;
const wide = () => {
  if (!globalThis.matchMedia?.(WIDE).matches) return false;
  const { cols, rects } = fold();
  return cols === 1 || rects.length > 0 && rects.every(([, , width]) => width >= WIDE_WIDTH);
};
const splitLists = new WeakMap();
const sheet = (route) => ["modal", "fullscreen"].includes(route?.getAttribute("navigationPresentation"));

let framing = null;
export const useSheets = (frame) => { framing = frame; };

const sheetDetents = new WeakMap(), TALLEST = "(100% - env(safe-area-inset-top, 0px) - 12px - env(safe-area-inset-bottom, 0px))";
function keptDetents(said) {
  const kept = [];
  for (const word of said.split(" ").filter(Boolean)) {
    const share = word.endsWith("%") ? Number(word.slice(0, -1)) : NaN, points = Number(word);
    const [kind, height] = word === "large" ? ["large", 100] : word === "medium" ? ["share", 50] : word === "fit-content" ? ["content", 0]
      : word.endsWith("%") ? share > 0 && share <= 100 ? share === 100 ? ["large", 100] : ["share", share] : []
      : Number.isFinite(points) && points > 0 ? ["points", points] : [];
    const last = kept.at(-1);
    if (kind && !(last && (last.kind === "large" || kind !== "large" && (last.kind !== kind || height <= last.height)))) {
      kept.push({ word, kind, height });
    }
  }
  return kept;
}
function selectedDetent(route) {
  const said = route.getAttribute("data-navigationdetent") ?? "";
  let chosen = sheetDetents.get(route);
  if (chosen?.said !== said) {
    const kept = keptDetents(said), initial = route.getAttribute("data-navigationinitialdetent");
    const { kind = "large", height = 100, word } = kept.find((d) => d.word === initial) ?? kept[0] ?? {};
    const css = kind === "share" ? `calc(${TALLEST} * ${word === "medium" ? ".5" : height / 100})` : kind === "points" ? `${height}px` : "";
    sheetDetents.set(route, chosen = { said, kind: kind === "content" ? "fit-content" : css ? "height" : null, css });
  }
  return chosen;
}
export function sheetFrame(routes, index, shownIn, inUse) {
  const route = routes[index], at = shownIn[index], pushed = at >= 0 && at !== index;
  if (at === index && !inUse.has(index)) sheetDetents.delete(route);
  const chosen = inUse.has(at) ? selectedDetent(routes[at]) : null;
  if (route.hasAttribute("data-exact-in-sheet") !== pushed) route.toggleAttribute("data-exact-in-sheet", pushed);
  if ((route.getAttribute("data-exact-detent") ?? null) !== (chosen?.kind ?? null)) {
    chosen?.kind ? route.setAttribute("data-exact-detent", chosen.kind) : route.removeAttribute("data-exact-detent");
  }
  if (route.style.getPropertyValue("--exact-sheet-detent") !== (chosen?.css ?? "")) {
    route.style.setProperty("--exact-sheet-detent", chosen?.css ?? "");
  }
}

export const overPage = (route) => {
  const p = route?.getAttribute("navigationPresentation");
  if (p !== "fullscreen") return p === "modal";
  const { backgroundColor: c = "rgba(1, 2, 3, 0)", backgroundImage: i = "none" } = getComputedStyle(route);
  return c !== "rgba(1, 2, 3, 0)" || i !== "none";
};

const excluded = (el) => el.hasAttribute("popover") || el.hasAttribute("data-exiting") || getComputedStyle(el).display === "none";
const rowPress = (el) => el.getAttribute("data-exact-router-press");
const rowHref = (el) => el.getAttribute("href") || null;
let routeMatches = () => false;
const linked = (href) => href?.startsWith("/") && !href.startsWith("//") && routeMatches(href);

function listRows(list) {
  const rows = [], walk = (parent) => {
    for (const el of parent.children) {
      if (excluded(el)) continue;
      const press = rowPress(el), href = rowHref(el);
      if (press !== null || href) rows.push({ el, press, href });
      else walk(el);
    }
  };
  walk(list);
  return rows;
}

export function pushingList(route, retained = splitLists.get(route)) {
  const open = new Map(), across = new Map(), memo = (m, el, f) => {
    let v = m.get(el);
    if (v === undefined) m.set(el, v = f(el));
    return v;
  };
  const passable = (el) => memo(open, el, (e) => !e.hasAttribute("navigationKey") && !excluded(e));
  const sideways = (el) => memo(across, el, (e) => {
    const s = getComputedStyle(e);
    return /flex/.test(s.display) && s.flexDirection.startsWith("row") || Number(e.getAttribute("data-exact-estimated-item-width")) > 0;
  });
  let empty = null;
  candidates: for (const el of route.querySelectorAll("[data-exact-list]")) {
    if (!passable(el)) continue;
    for (let up = el.parentElement; up !== route; up = up.parentElement) {
      if (!up || !passable(up) || up.hasAttribute("data-exact-list") && !sideways(up)) continue candidates;
    }
    if (sideways(el)) continue;
    const rows = listRows(el), found = { list: el, rows };
    if (rows.some((r) => r.press === "true" || r.press === null && linked(r.href))) return found;
    if (el === retained && !rows.length) empty = found;
  }
  return empty;
}

export function splitOf([route]) {
  if (typeof globalThis.getComputedStyle !== "function" || typeof globalThis.matchMedia !== "function") {
    if (route) splitLists.delete(route);
    return { width: 0, list: null, rows: [] };
  }
  const said = route?.getAttribute("navigationSplit"), explicit = Number(said);
  const found = route && said !== "none" && !sheet(route) ? pushingList(route) : null;
  const width = route && said !== "none" && !sheet(route) && wide() && /^(absolute|fixed)$/.test(getComputedStyle(route).position)
    ? Number.isFinite(explicit) && explicit > 0 ? explicit : found ? 320 : 0 : 0;
  if (route) {
    if (found && (width || splitLists.has(route))) splitLists.set(route, found.list);
    else splitLists.delete(route);
  }
  return { width, list: found?.list, rows: found?.rows ?? [] };
}

function unselectedWithin(nav, keepList) {
  const key = nav.getAttribute("navigationKey"), panels = panelsOf(nav), stacks = panels.length ? panels.map(routesIn) : [routesIn(nav)];
  const at = stacks.findIndex((routes) => routes.some((r) => r.getAttribute("navigationKey") === key)), routes = stacks[at] ?? [], top = routes.find((r) => r.getAttribute("navigationKey") === key);
  const beside = keepList && routes[0]?.getAttribute("data-exact-split") === "list" && !sheet(top) ? routes[0] : top;
  return at < 0 ? [] : [...panels.filter((_, i) => i !== at), ...routes.filter((r) => r !== top && r !== beside)];
}
export function unselected(nav) { return unselectedWithin(nav, true); }
export function unselectedForHead(nav) { return unselectedWithin(nav, false); }
export function routeFlags(root) {
  const off = new Set([...root.querySelectorAll("[navigationBack]")].flatMap((nav) => unselected(nav))), seen = new Map();
  const at = (el) => {
    if (!el || el === root) return 0;
    let v = seen.get(el);
    if (v === undefined) seen.set(el, v = Math.max(off.has(el) ? el.style.visibility === "hidden" ? 2 : 1 : 0, at(el.parentElement)));
    return v;
  };
  return at;
}

const routesOf = (nav) => stacksOf(nav).find((routes) => routes.some((r) => r.getAttribute("navigationKey") === nav.getAttribute("navigationKey"))) ?? [];
const selectedRoute = (nav) => routesOf(nav).find((r) => r.getAttribute("navigationKey") === nav.getAttribute("navigationKey"));
const agentParameters = ["agent", "seed", "locale", "formatLocale", "timeZone", "epoch", "storage", "failFetch"];

export function historyURL(path) {
  const facts = AGENT_ADMITTED ? launched() : null, url = new URL(location.href), route = new URL(path.startsWith("/") ? "/." + path : path, url);
  url.pathname = route.pathname;
  url.search = route.search;
  url.hash = route.hash;
  if (facts?.has("agent")) {
    for (const key of agentParameters) if (facts.has(key)) url.searchParams.set(key, facts.get(key));
  }
  return url.href;
}

const headerOf = (route) => {
  const header = viewChildren(route).find((child) => child.localName === "header");
  return header?.matches("[popover]") ? undefined : header;
};
const unseen = (el) => {
  const route = el.closest("[navigationKey]");
  for (let at = el; at !== route && at.parentElement; at = at.parentElement) {
    const own = getComputedStyle(at).visibility;
    if (own !== getComputedStyle(at.parentElement).visibility) return own !== "visible";
  }
  const nav = route?.parentElement?.closest("[navigationBack]");
  const stacked = !!nav && nav.getAttribute("navigationKey") !== route.getAttribute("navigationKey");
  return getComputedStyle(el).visibility !== "visible" && !stacked;
};
const isRoute = (el) => el.hasAttribute("navigationKey") && !!el.parentElement?.closest("[navigationBack]");
const authored = "[data-exact-said~=\"appearance\"]";
const siteHeader = (header, links = 0) => {
  const holds = (el, menu) => [...el.children].some((child) => {
    const inMenu = menu || child.matches("[popover], dialog");
    return child.localName === "nav" || !inMenu && child.matches("a[href], [role=link]") && ++links > 1 || holds(child, inMenu);
  });
  return holds(header, false);
};
const markSites = (route) => {
  for (const child of viewChildren(route)) if (child.localName === "header") child.toggleAttribute("data-exact-site", siteHeader(child));
};
const asWritten = (header) => header.matches(`${authored}, [data-exact-site]`);

function opens(el) {
  if (el.localName !== "button") return false;
  const commanded = document.getElementById(el.getAttribute("commandfor") || "");
  if (commanded) {
    const command = el.getAttribute("command") ?? "";
    return commanded.hasAttribute("popover") && /^(show|toggle)-popover$/i.test(command) || commanded.localName === "dialog" && /^show-modal$/i.test(command);
  }
  return !!document.getElementById(el.getAttribute("popovertarget") || "")?.hasAttribute("popover") && !/^hide$/i.test(el.getAttribute("popovertargetaction") ?? "");
}

function barItems(route, header) {
  if (route.getAttribute("data-navigationbar") === "none" || viewChildren(route)[0] !== header || asWritten(header) || unseen(header)) return null;
  const heading = "[data-exact-text][role=heading]", press = "[data-exact-on~=\"press\"]", layer = (el) => el.matches("[popover], dialog") || unseen(el);
  const holds = (el) => [...el.children].some((child) => !layer(child) && (child.matches(heading) || holds(child)));
  const disabled = (el) => el.matches("button[disabled]") && !el.hasAttribute("role") && currentRoot?.getAttribute("aria-busy") !== "true";
  const box = (el) => el.localName === "div" ? !el.hasAttribute("data-exact-text") : /^(main|header|nav|section|footer|article|aside)$/.test(el.localName);
  let headings = 0, tap = null, placed = 0, unplaced = false, searches = 0, tablists = 0;
  const items = [], walk = (node) => {
    for (const child of node.children) {
      if (layer(child)) continue;
      if (child.matches(`[role=tablist], input[type="search"], ${authored}`)) {
        placed++;
        if (child.matches('input[type="search"]') && searches++ || child.matches("[role=tablist]") && tablists++) unplaced = true;
        continue;
      }
      if (child.matches(heading)) headings++;
      else if (child.matches(press) || opens(child) || disabled(child) && !holds(child)) {
        if (!tap && child.matches(press) && holds(child)) walk(tap = child);
        else items.push(child);
      } else if (child.matches("[role=status]") && !holds(child)) placed++;
      else { unplaced ||= !box(child); walk(child); }
    }
  };
  walk(header);
  return headings === 1 || headings === 0 && !unplaced && (items.length > 0 || placed > 0) ? items : null;
}

export function markBars(node) {
  for (const child of node.children) {
    if (child.hasAttribute("navigationKey")) markSites(child);
    const header = isRoute(child) && headerOf(child);
    if (header) header.toggleAttribute("data-exact-bar", !!barItems(child, header));
    markBars(child);
  }
}

const titleOf = (route) => {
  const header = headerOf(route);
  for (const el of header && !unseen(header) ? header.getElementsByTagName("*") : []) {
    if (el.matches("h1, h2, h3, h4, h5, h6, [role=heading]") && !unseen(el)) return el.textContent.trim();
  }
  return "";
};
let currentRoot = null, saidTitle = null, appName = null;
export function routeTitle(root) {
  for (const nav of root?.getElementsByTagName("*") ?? []) {
    if (nav.hasAttribute("navigationBack")) return titleOf(selectedRoute(nav)) || null;
  }
  return null;
}
export function pageTitle(said = saidTitle) {
  saidTitle = said;
  appName ??= document.querySelector("meta[property=\"og:site_name\"]")?.content ?? document.title;
  const title = said ?? routeTitle(currentRoot) ?? appName;
  if (document.title !== title) document.title = title;
}

// Legacy history router retired per LLP 1210.004 D2; stateless projection adapter kept for host/web-js compatibility.
const queue = [];
let root = null, log = () => {}, pop = null, last = null;
const commit = () => {};
const settled = () => {};

export const navigation = {
  get traversing() { return null; },
  get personScrolls() { return 0; },
  connect(hostRoot, _dispatch, journal, _back = null, _goTo = null, matchesRoute = () => false) {
    currentRoot = hostRoot;
    root = hostRoot;
    log = journal ?? (() => {});
    routeMatches = matchesRoute;
  },
  apply() {},
  project(hostRoot) {
    currentRoot = hostRoot;
    root = hostRoot;
    if (hostRoot) markBars(hostRoot);
    pageTitle();
    void framing;
  },
  back() { return { back: false, retired: true }; },
  observation() { return { url: globalThis.location ? location.pathname + location.search : "/", retired: true }; },
};

export { queue, sheet, commit, root, log, settled, AGENT_ADMITTED, agentParameters, pop, last };
