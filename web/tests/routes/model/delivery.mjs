import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {once} from '../../support/differential.mjs';
import {browserGenerated, browserNamed, evidence, scriptCases, sources} from './delivery-schedules.mjs';
import awaited from './delivery-awaited.json';

const previous = name => readFileSync(new URL(`./ffdc3387/route-${name}.js`, import.meta.url), 'utf8');
const priorSession = previous('session'), priorCommit = previous('commit'), priorReceipt = previous('receipt');
const priorFocus = previous('focus');
const table = (tabs, orders) => `routes nav
  ${tabs ? 'tab ' : ''}home "/"
${(orders ? ['a','b','c','r','x','y','z'] : ['a','b','x','y']).map(name => `    ${name} "/${name}"`).join('\n')}
${tabs ? '  tab other "/other"\n' : ''}`;
const action = (id, body) => ({id, body});
function fixture(tabs, actions, orders = false, presentation = false, task = '', scroller = false, own = false) {
  const edits = Array.from({length: 10}, (_, i) => action('edit' + (i+1), 'count = ' + (i+1)));
  const visit = 'text `${visit.tab}|${visit.id}|${visit.url}` testId="router-visit"\n';
  const stack = own ? `column navigationKey=\`\${visit.id}\`\n            ${visit}            Draft(id=visit.id)\n` : visit;
  return table(tabs, orders) + 'component Walk\n  state count = 0\n  state saved = nav\n' + task +
    [...actions, ...edits].map(({id, body}, i) => `  action apply${i}\n    ${body}\n`).join('') +
    (presentation ? '  state navigations = 0\n  action follow(url: string)\n    navigations = navigations + 1\n    nav = go(nav, url)\n' : '') +
    '  view\n    main' + (scroller ? ' height=150 overflow="auto" testId="shared-scroll"' : '') + (presentation ? ' navigationKey=`${top(nav).id}` navigate=follow' : '') +
    '\n      text top(nav).url testId="top"\n      text `${top(nav).id}` testId="visit"\n      text `${count}` testId="count"\n' +
    (presentation ? '      header\n        text top(nav).url role="heading" testId="heading"\n      text `${navigations}` testId="navigations"\n' : '') +
    [...actions, ...edits].map(({id}, i) => `      button press=apply${i} testId="${id}"\n        text "${id}"\n`).join('') +
    (scroller ? '      text "Scroll extent" height=1200 min-height=1200\n' : '') +
    (orders ? '      link href="/x#details" testId="fragment-link"\n        text "Details"\n'
      + '      text "Details" id="details" testId="details"\n'
      + '      text "function routeGates(){ function turn(body){" testId="marker"\n'
      + '      text top(nav).tab testId="router-tab"\n'
      + (tabs ? '      for tab in nav.tabs key=tab.name\n        for visit in tab.stack key=visit.id\n          '
        : '      for visit in stack(nav) key=visit.id\n        ') + stack : '') +
    (own ? `component Draft
  props
    id: number
  state draft = 0
  action edit(value: number)
    draft = value
  view
    text \`\${id}|\${draft}\` testId="own-value"
    button press=edit(7) testId=\`own-edit7-\${id}\`
      text "Edit seven"
    button press=edit(8) testId=\`own-edit8-\${id}\`
      text "Edit eight"
` : '');
}
const pushes = ['a', 'b', 'x', 'y'].map(p => action('push-' + p, `nav = push(nav, "/${p}")`));
const saved = [action('save', 'saved = nav'), action('saved', 'nav = saved'),
  action('saved-push', 'nav = push(saved, "/a")'), action('saved-replace', 'nav = replace(saved, "/a")')];
const shared = [...pushes, ...saved, action('go-a', 'nav = go(nav, "/a")'), action('go-home', 'nav = go(nav, "/")'),
  action('open-home', 'nav = open(nav, "/")'), action('replace-x', 'nav = replace(nav, "/x")')];
const ordered = [...shared, action('push-c', 'nav = push(nav, "/c")'), action('push-z', 'nav = push(nav, "/z")'),
  action('push-r', 'nav = push(nav, "/r")'), action('replace-r', 'nav = replace(nav, "/r")'),
  action('back', 'nav = back(nav)'), action('back-twice', 'nav = back(back(nav))')];
const redirect = `  state redirect = false
  action pushArrival
    redirect = false
    nav = push(nav, "/x")
  task pushOnArrival when redirect
    after(1, pushArrival)
  state replaceDue = false
  action replaceArrival
    replaceDue = false
    nav = replace(nav, "/x")
  task replaceOnArrival when replaceDue
    after(1, replaceArrival)
`;
export const deliveryFixtures = {
  scalar: fixture(false, shared),
  tabs: fixture(true, [...shared, action('back', 'nav = back(nav)'),
    action('home', 'nav = select(nav, "home")'), action('other', 'nav = select(nav, "other")')]),
  // A saved-router store is the only operation that can select release traversal here.
  saved: fixture(true, [...pushes, ...saved.filter(a => a.id !== 'saved')]),
  'order-tabs': fixture(true, [...ordered, action('home', 'nav = select(nav, "home")'),
    action('other', 'nav = select(nav, "other")')], true),
  'order-scalar': fixture(false, [...ordered.filter(a => !a.id.startsWith('back')),
    action('go-x', 'nav = go(nav, "/x")')], true),
  'order-shared-scroll': fixture(true, [...ordered, action('other', 'nav = select(nav, "other")')], true, false, '', true),
  'order-presentation': fixture(true, ordered, true, true),
  'order-redirect': fixture(true, [...ordered, action('back-push', 'redirect = true\n    nav = back(nav)'),
    action('back-replace', 'replaceDue = true\n    nav = back(nav)')], true, false, redirect),
  'order-own': fixture(true, ordered, true, false, '', false, true),
};

function select(source, key, enabled) {
  const start = `/*${key}{*/`, end = `/*}${key}*/`;
  return source.replaceAll(new RegExp(RegExp.escape(start) + '([\\s\\S]*?)/\\*}else\\{\\*/([\\s\\S]*?)' +
    RegExp.escape(end), 'g'), (_, yes, no) => enabled ? yes : no);
}

function legacy(id, profile) {
  const tabs = id !== 'scalar';
  const development = profile === 'development';
  // The archived no-scroller session is assembled with the same selections as these fixtures.
  const capture = `
function routeCapture(){if(!published||traversing||publishing)return;
const focus=routePath(document.activeElement);if(focus.length)navigation.updateCurrentEntry({state:{...current(),focus,focusVisit:routeTop()[0],focusFrame:routeOwner(document.activeElement)}});}
function routeHeading(node=r,within=false){if(node.inert||node.hidden)return;within||=!!node.getAttribute('data-route-frame');if(within&&(/^h[1-6]$/i.test(node.tagName)||node.getAttribute('role')==='heading'))return routeVisible(node)?node:null;for(const child of node.children){const heading=routeHeading(child,within);if(heading)return heading;}}
function routeRestore(){let node=routeNode(current().focus,current().focusVisit,current().focusFrame);if(!routeVisible(node)){node=routeHeading()||routeHeading(r,true);if(node)node.setAttribute('tabindex','-1');}node?.focus({preventScroll:true});}
`;
  let source = priorSession + capture + priorFocus + priorCommit + priorReceipt;
  for (const [key, selected] of Object.entries({
    'tab-focus': tabs, 'path-params': false, ancestor: false, fallback: false,
    back: development || id === 'tabs', replace: true, tabs, 'private-visit': false, visit: !tabs,
  })) source = select(source, key, selected);
  for (const [anchor, body] of [
    ['/*route.retire*/', development ? 'routeRetire(nav);' : ''],
    ['/*arrival.pane*/', "r.querySelector('[data-k=n0]')"],
    ['/*arrival.overlay*/', ''],
    ['/*route.blur*/', ''],
  ]) source = once(source, anchor, body);
  if (!tabs) for (const [anchor, replacement] of [
    ['function routeCommit(){', 'function routeCommit(visit){'],
    ['target=!traversing&&!tabChanged&&changed&&now.length<old.length&&routeTarget(top)',
      'target=!traversing&&!tabChanged&&changed&&now.length<old.length&&(visit?.[0]===nav?visit[1]:routeTarget(top)[0])'],
    ['pending=target.key;navigation.traverseTo(target.key);', 'pending=target;navigation.traverseTo(target);'],
  ]) source = once(source, anchor, replacement);
  return source;
}

function instrument(source, id, profile, archived, seed) {
  if (archived) {
    const start = id === 'scalar' ? 'const routeRoot=' : 'function routeShape(value)';
    source = once(source, new RegExp(RegExp.escape(start) + '[\\s\\S]+?(?=let s0=)'), legacy(id, profile));
    if (id === 'scalar') {
      // The old visit runtime took the stamp's values directly and queried the native target.
      const runtime = readFileSync(new URL('./ffdc3387/visit.js', import.meta.url), 'utf8');
      source = once(source, 'const sources=[', runtime + 'const sources=[');
      source = once(source, /(function turn\(body\)\{[\s\S]*?)prepared=view\(\);commitView\(\);/,
        '$1const visit=routeState();prepared=view();commitView(visit);');
      source = once(source, 'function commitView(){patch(r,prepared);routeCommit();}',
        'function commitView(visit){patch(r,prepared);routeCommit(visit);}');
    }
  }
  if (seed === 'toolbar') source = once(source, 'if(writing){writing=false;return;}',
    "if(writing){writing=false;return;}if(navigationType==='traverse')return;");
  if (seed === 'kept') source = once(source, 'for(const [i,v]of edits)applyWrite(i,v);',
    'for(const [i,v]of edits)applyWrite(i,v===7?0:v);');
  if (seed === 'memory') source = once(source, /requests\.delete\(key\);\s*(?=if\(active\))/, '');
  if (seed === 'always-push') source = once(source,
    'stamp(url,nav.tabs.some(([,stack])=>stack.some(e=>e===request.visit)));', 'stamp(url,true);');
  if (seed === 'forward') source = once(source, 'routeRestore();', 'globalThis.dropForward();routeRestore();');
  source = once(source, /function routeCommit\((?:visit)?\)\{publishing\+\+;try\{if\(publishing>1\)return;/,
    `globalThis.requestsRemembered=()=>typeof requests==='undefined'?Number(typeof pending!=='undefined'&&!!pending):requests.size;
     globalThis.routeVisits=()=>({
       requested:new Map(typeof requests==='undefined'?[]:Array.from(requests,([key,request])=>[key,request.visit])),
       live:nav.tabs?.flatMap(([,stack])=>stack)??nav.stack
     });
     $&globalThis.countPublication();`);
  return once(source, 'function turn(body){', 'function turn(body){globalThis.countTurn();');
}

const actionIds = actions => actions.map(({id}) => id);
const authored = {
  scalar: actionIds(shared),
  tabs: [...actionIds(shared), 'back', 'back', 'home', 'other'],
  saved: actionIds([...pushes, ...saved.filter(a => a.id !== 'saved')]),
};

const forward = state => state.entries.slice(state.at+1).map(e=>e.url);
const unique = xs => [...new Set(xs)];
async function walk(make, events, archived = false) {
  const page = make();
  await page.browser(['cold','/']);
  const frames = [page.details()], failures = {};
  const fail = (id, i) => { failures[id] ??= i; };
  const edits = new Map();
  let offered = 0, accepted = 0, replayed = 0;
  const mismatches = [];
  for (const [i, event] of events.entries()) {
    const before = frames.at(-1);
    const [kind, arg, mode] = event;
    if (kind === 'browser-replay') {
      let receipts = await page.replay(evidence.get(arg), mode);
      if (!receipts) {
        mismatches.push({trace:arg, keys:before.owed.map(([,key]) => key)});
        // Older implementations can submit fewer requests. Deliver the requests they made
        // with the measured single-request schedule when there is one.
        if (before.owed.length === 1) receipts = await page.replay(evidence.get('chromium/single'));
      } else replayed++;
      for (const receipt of receipts ?? []) {
        if (receipt.person && (receipt.turns !== 1 || receipt.top !== receipt.address)) fail('person', i);
        if (!receipt.person && receipt.turns !== 0) fail('agreement', i);
      }
    } else if (kind === 'person' && mode) {
      const announce = evidence.get(mode).find(([type]) => type === 'navigate');
      await page.browser(['person', arg, announce]);
    } else await page.browser(kind === 'reload' ? ['reload'] : event);
    const after = page.details();
    frames.push(after);
    if (event[0] === 'action' || event[0] === 'pageshow' && event[1]) {
      offered++;
      if (after.publications > before.publications) accepted++;
    }
    if (event[0] === 'receipt' && event[2] !== 'swallowed'
        && before.owed[event[1]] && after.turns !== before.turns) fail('agreement', i);
    if (event[0] === 'person' && before.entries[before.at+event[1]]) {
      const destination = before.entries[before.at+event[1]];
      if (after.turns !== before.turns+1 || after.top !== destination.url) fail('person', i);
    }
    if (event[0] === 'action' && event[1].startsWith('edit') && after.entries.some(e=>e.value !== undefined))
      edits.set(after.value, {url: before.top, visit: before.visit});
    if (!archived) {
      const requested = event[0] === 'action' && /^edit\d+$/.test(event[1]) ? Number(event[1].slice(4)) : null;
      const wanted = event[0] === 'reload' ? 0 : requested ?? before.value;
      if (after.value !== wanted) fail('kept', i);
    }
    for (const [, url, visit, value] of after.entryWrites.slice(before.entryWrites.length)) {
      const edit = edits.get(value);
      if (edit && (edit.url !== url || edit.visit !== visit)) fail('kept', i);
    }
    if (after.owed.length === 0) {
      const entry = after.entries[after.at];
      if (after.top !== entry.url || after.top !== entry.top?.[2] || after.visit !== entry.top?.[0])
        fail('agreement', i);
      if (after.remembered) fail('memory', i);
      if (edits.has(after.value) && after.top === entry.url && entry.top?.[0] === after.visit && entry.value !== after.value)
        fail('kept', i);
    }
  }
  return {failures, frames, offered, accepted, replayed, mismatches};
}

function compareForward(actual, control, events) {
  const branches = [];
  // Compare a settled authored move from the same browser history. A pending native move may
  // have restored Forward by the next event without any history entry being added or removed.
  for (const [i, event] of events.entries()) {
    if (event[0] !== 'action') continue;
    const a = actual.frames[i], b = control.frames[i];
    if (a.at !== b.at || JSON.stringify(a.entries.map(e=>e.url)) !== JSON.stringify(b.entries.map(e=>e.url))) continue;
    let j = i + 1;
    while (j < events.length && ['receipt','reject','silent','reject-delivered','browser-replay'].includes(events[j][0])) j++;
    const after = actual.frames[j], before = control.frames[j];
    if (after.owed.length || before.owed.length || after.top !== before.top) continue;
    if (!forward(before).some((url, n, list) =>
      forward(after).filter(u=>u===url).length < list.slice(0,n+1).filter(u=>u===url).length)) continue;
    const arriving = before.entries[before.at], written = after.entries[after.at];
    const departure = actual.frames[j-1];
    const requested = departure.routeVisits.requested.get(arriving.key);
    if (requested && after.routeVisits.live.includes(requested) &&
        arriving.url !== before.top && after.at === before.at + 1 &&
        after.entries[before.at].key === arriving.key && written.url === after.top &&
        written.top?.[0] === after.visit && !departure.entries.some(e=>e.key===written.key)) {
      branches.push({control: {at:before.at, view:before.top, entries:before.entries},
        settled: {at:after.at, view:after.top, entries:after.entries}});
    } else actual.failures.forward ??= j - 1;
  }
  return branches;
}

function totals() {
  return {walks:0, failing:0, offered:0, accepted:0, replayed:0, mismatches:0, invariants:{}};
}

function countWalk(result, run, events) {
  result.walks++;
  result.offered += run.offered;
  result.accepted += run.accepted;
  result.replayed += run.replayed;
  result.mismatches += run.mismatches.length;
  if (Object.keys(run.failures).length) result.failing++;
  for (const [law, at] of Object.entries(run.failures)) {
    const witness = events.slice(0, at + 1);
    result.invariants[law] ??= {count:0, witness};
    const total = result.invariants[law];
    total.count++;
    if (witness.length < total.witness.length) total.witness = witness;
  }
}

async function walkSet(cases, factory, count, browser) {
  const results = {}, rows = [], failures = [], mismatches = [];
  for (const profile of ['development','release']) {
    const previousTotal = results['previous/'+profile] = totals();
    const currentTotal = results['current/'+profile] = totals();
    for (const item of cases) {
      const {name, fixture, events, required} = item;
      const measured = sources(item);
      assert.ok(events.length <= 10);
      const previous = await walk(factory(fixture, profile, 'previous'), events, true);
      const current = await walk(factory(fixture, profile, 'current'), events);
      const branches = compareForward(current, previous, events);
      if (browser && branches.length && (!name.startsWith('seed-') || Number(name.slice(5)) < 24))
        console.info('ROUTE_DELIVERY_BRANCH ' + JSON.stringify({profile, name, branches}));
      if (name === 'saved-push' || name === 'saved-replace')
        assert.deepEqual(forward(current.frames.at(-1)), ['/b'], name + ' keeps the original Forward entry');
      if (required && current.mismatches.length) mismatches.push({profile, name, fixture, ...current.mismatches[0]});
      if (!name.startsWith('seed-')) rows.push({profile, name, evidence:measured,
        previous:Object.keys(previous.failures).sort(), current:Object.keys(current.failures).sort(),
        replayed:[previous.replayed,current.replayed], archivedDifferences:previous.mismatches});
      for (const [law, at] of Object.entries(current.failures))
        failures.push({profile, name, law, fixture, evidence:measured, witness:events.slice(0, at + 1)});
      countWalk(previousTotal, previous, events);
      countWalk(currentTotal, current, events);
    }
    if (browser) {
      const {fixture, events} = browserNamed.find(row => row.name === 'replace-release-late-receipt');
      const previous = await walk(factory(fixture, profile, 'previous'), events);
      const control = await walk(factory(fixture, profile, 'current'), events);
      assert.deepEqual(compareForward(control, previous, events), []);
      assert.equal(control.failures.forward, undefined, 'corrective replacement keeps the existing Forward entry');
      const pushed = await walk(factory(fixture, profile, 'current', 'always-push'), events);
      assert.deepEqual(compareForward(pushed, previous, events), [], 'the replaced visit cannot excuse a corrective push');
      assert.equal(pushed.failures.forward, events.length - 1, 'an unconditional push loses the existing Forward entry');
    }
    if (browser) for (const [name, seed, laws] of [
      ['toolbar-control', 'toolbar', {person:2, agreement:2}],
      ['edit-control', 'kept', {kept:2}],
      ['authored-receipt-control', 'memory', {memory:3}],
      ['authored-receipt-control', 'forward', {forward:3}],
    ]) {
      const {fixture,events} = browserNamed.find(row=>row.name===name);
      const control = await walk(factory(fixture,profile,'current'),events);
      assert.deepEqual(control.failures, {}, name + ' accepts without the seed');
      const seeded = await walk(factory(fixture,profile,'current',seed),events);
      if (seed === 'forward') assert.deepEqual(compareForward(seeded, control, events), [], 'plain Back owes Forward');
      assert.deepEqual(seeded.failures, laws, name + ' refuses the seed on its own invariant');
    }
  }
  for (const [name, result] of Object.entries(results)) {
    assert.equal(result.walks, cases.length, name + ' visits every delivery walk');
    assert.ok(result.accepted >= count && result.accepted >= 0.9 * result.offered,
      `${name} accepts ${result.accepted} of ${result.offered} authored requests and edits`);
  }
  return {results, rows, failures, mismatches};
}

export async function delivery(make) {
  const started = performance.now();
  const rawLength = process.env.EXACT_ROUTE_MODEL_LENGTH;
  if (rawLength !== undefined && (!rawLength.trim() || !Number.isSafeInteger(Number(rawLength)) || Number(rawLength) < 1)) {
    throw new RangeError(`EXACT_ROUTE_MODEL_LENGTH must be a positive integer, got ${JSON.stringify(rawLength)}`);
  }
  const length = rawLength === undefined ? 2 : Number(rawLength);
  const rawCount = process.env.EXACT_ROUTE_DELIVERY_COUNT;
  if (rawCount !== undefined && (!rawCount.trim() || !Number.isSafeInteger(Number(rawCount)) || Number(rawCount) < 24)) {
    throw new RangeError(`EXACT_ROUTE_DELIVERY_COUNT must be an integer >= 24, got ${JSON.stringify(rawCount)}`);
  }
  const count = rawCount === undefined ? (length >= 3 ? 2000 : 24) : Number(rawCount);
  const fixtures = new Map();
  function factory(id, profile, version, seed = '') {
    const key = JSON.stringify([id, profile, version, seed]);
    if (!fixtures.has(key)) fixtures.set(key, () => make(id, profile, version + seed,
      source => instrument(source, id, profile, version === 'previous', seed)));
    return fixtures.get(key);
  }
  const browserCases = [...browserNamed, ...Array.from({length:count}, (_, seed) => browserGenerated(seed))];
  const browser = await walkSet(browserCases, factory, count, true);
  console.info('ROUTE_DELIVERY_BROWSER ' + JSON.stringify({...browser, seeds:8, ms:Math.round(performance.now()-started)}));
  if (length >= 3) {
    const informational = await walkSet(scriptCases(count, authored), factory, count, false);
    console.info('ROUTE_DELIVERY_PAGE_SCRIPT ' + JSON.stringify(informational));
  }
  assert.deepEqual(browser.mismatches.slice(0, 12), [], 'required browser traces replay against the emitted session');
  const names = new Set(browserCases.map(row => row.name));
  const actual = browser.failures.map(({profile, name, law}) => profile + '/' + name + '/' + law).sort();
  const expected = Object.entries(awaited).flatMap(([law, {named, seeds}]) => {
    for (const name of named) assert.ok(names.has(name), 'awaited browser walk exists: ' + name);
    return [...named, ...seeds.filter(seed => seed < count).map(seed => 'seed-' + seed)]
      .flatMap(name => ['development/' + name + '/' + law, 'release/' + name + '/' + law]);
  }).sort();
  assert.deepEqual(actual, expected, 'the measured browser failures match the ledger');
}
