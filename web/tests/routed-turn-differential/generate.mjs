import { once, random } from '../support/differential.mjs';

export const defaultSeeds = [0, 1, 2, 3, 4, 5, 6, 7];
export const modes = ['release', 'development'];
export const width = 800;
export const height = 600;
export const reply = { names:['Ready','Extra'] };

export const tabCounts = [0,2,3];
export const rowCounts = [8,64];
export const lifetimes = [false,true];
export const initial = {cart:0,query:'',readKey:'',choice:'b',dropped:false,own:0};

const names = ['home','other','cart'];
const op = (op, id) => ({op, ...(id === undefined ? {} : {id})});
const press = id => op('press', id);
const open = press('open');
const back = press('back');
const browserBack = op('browser-back');
const forward = op('browser-forward');
const finish = op('finish');
const start = press('start');
const edit = op('type');
const reload = op('reload');

export async function fixtures() {
  const fixtures = [];
  for (const tabs of tabCounts) for (const rows of rowCounts) for (const retired of lifetimes) {
    const trees = names.slice(0, tabs || 1).map((name, i) => {
      const base = i === 0 ? '' : '/' + name;
      const param = i % 2 ? 'b' : 'a';
      return {
        name, root:base || '/', detail:`${base}/detail/${param}`, leaf:`${base}/detail/${param}/more`,
        detailName:`${name}Detail`, leafName:`${name}More`,
      };
    });
    fixtures.push({
      id:`tabs-${tabs}-rows-${rows}-${retired ? 'retired' : 'covered'}`,
      tabs, rows, retired, trees, viewport:retired, select:!retired || tabs === 3,
      entries:trees.flatMap(t => [t.root,t.detail,t.leaf]),
    });
  }
  const source = await Bun.file('apps/web-fixture/turn-shop/back-members/app.contract').text();
  fixtures.push({id:'back-members', source, discover_home:true, tabs:2, entries:['/','/detail','/other']});
  return fixtures;
}

export function contract(f, origin, state = {}) {
  if (f.source) return once(f.source,'https://turn.example/detail-rows',origin + '/__turn/detail-rows');
  const {tabs, trees, rows, retired, viewport, select, replyPrefix} = f;
  const frame = (indent, entry) => [
    `${indent}column navigationKey=\`\${${entry}.id}\` testId=\`visit-\${${entry}.name}\`:`,
    `${indent}  Visit(name=${entry}.name, param=${entry}.params.id)`,
    `${indent}  if ${entry}.name == "home":`,
    `${indent}    ${f.scroller === false ? 'column' : 'list virtualized=false listStyle="none"'} testId="list-stock":`,
    `${indent}      for item in range(${rows}) key=item:`,
    `${indent}        button press=add testId=\`add-\${item}\`:`,
    `${indent}          text \`Add \${item}\``,
    `${indent}    section testId="section-search":`,
    `${indent}      for item in range(${rows}).filter(i => query == "" || i % 2 == 0) key=item:`,
    `${indent}        Row(item=item, cart=total)`,
    ...(replyPrefix ? [`${indent}  if ${entry}.name.startsWith("home"):`] : []),
    `${indent}    section testId="section-resource":`,
    `${indent}      for label in ${state.answerReady ? JSON.stringify(reply.names) : "answers.names"} key=label:`,
    `${indent}        text label testId=\`result-\${label}\``,
  ];
  const destinations = trees.flatMap(t=>[[t.name,t.detail],[t.detailName,t.leaf]]);
  const next = destinations.reduceRight((otherwise,[route,url])=>
    `top(nav).name == "${route}" ? "${url}" : (${otherwise})`, 'top(nav).url');
  const source = [
    'routes nav:',
    ...trees.flatMap(t => [
      `  ${tabs ? 'tab ' : ''}${t.name} "${t.root}":`,
      `    ${t.detailName} "${t.detail.replace(/\/[ab]$/,'/:id')}":`,
      `      ${t.leafName} "${t.leaf.replace(/\/[ab]\//,'/:id/')}"`,
    ]),
    '  notfound', '',
    'type Rows = { names: string[] }',
    'source readRows(key: string) -> Rows:',
    `  url "${origin}/__turn/rows/{key}"`,
    ...(viewport ? ['type Window = { width: number, height: number }'] : []),
    'component App:',
    `  state cart = ${state.cart ?? initial.cart}`,
    `  state query = ${JSON.stringify(state.query ?? initial.query)}`,
    `  state readKey = ${JSON.stringify(state.readKey ?? f.bootKey ?? initial.readKey)}`,
    ...(select ? [`  state dropped = ${state.dropped ?? initial.dropped}`, `  state choice = ${JSON.stringify(state.choice ?? initial.choice)}`] : []),
    '  state divisor = 0',
    '  derive total = `Cart ${cart}`',
    ...(state.answerReady
      ? ['  resource answers = readRows(readKey) when readKey == "reattach" as shape Rows else empty()']
      : ['  resource answers = readRows(readKey) when readKey != "" as shape Rows else empty()']),
    ...(viewport ? ['  resource viewport = exactViewport() as shape Window'] : []),
    '  action add:', f.changedLogic ? '    cart = 2 - cart' : '    cart = 1 - cart',
    '  action edit(value: string):', '    query = value.slice(0, 1)',
    '  action start:', '    readKey = "late"',
    '  action stop:', '    readKey = ""',
    '  action refuse:', '    cart = 1 - cart', '    cart = 1 / divisor',
    '  action open:', `    nav = push(nav, ${next})`,
    '  action place:', '    showModal("visit-target")',
    '  action back:', '    nav = back(nav)',
    ...(tabs ? ['  action pick(tab: string):', '    nav = select(nav, tab)'] : []),
    ...(select ? ['  action drop:','    dropped = true'] : []),
    '  view:',
    '    main navigationKey=`${top(nav).id}` aria-label=top(nav).name testId="frame":',
    '      text total testId="state-cart-label"',
    '      text `${cart}` testId="state-cart"',
    '      text query testId="state-query"',
    '      text readKey testId="state-readKey"',
    '      text `${pending(answers)}` testId="pending"',
    '      input input=edit value=query aria-label="Search" testId="search"' + (f.field ? ' ' + f.field : ''),
    '      button press=start testId="start":', '        text "Fetch"',
    '      button press=stop testId="stop":', '        text "Cancel fetch"',
    '      button press=refuse testId="refuse":', '        text "Refuse"',
    '      button press=open testId="open":', '        text "Open detail"',
    '      button press=back testId="back":', '        text "Back"',
    '      button press=place testId="place":', '        text "Focus field"',
    '      dialog id="visit-target":',
    '        input autofocus=true aria-label="Visit field" testId="visit-field"',
    ...(viewport ? ['      text `${viewport.width},${viewport.height}` testId="viewport"'] : []),
    ...(select ? [
      '      select value=choice aria-label="Choice" testId="choice":',
      '        option "Alpha" value="a"',
      '        if !dropped:',
      '          option "Beta" value="b"',
      '      button press=drop testId="drop":', '        text "Remove Beta"',
      '      text `${dropped}` testId="state-dropped"',
      '      text choice testId="state-choice"',
    ] : []),
    ...(!tabs ? [] : trees.flatMap(t => [
      `      button press=pick("${t.name}") role="tab" aria-selected=(nav.tab == "${t.name}") testId="tab-${t.name}":`,
      `        text "${t.name}"`,
    ])),
    ...(retired ? ['      for entry in [top(nav)] key=entry.id:', ...frame('        ', 'entry')] : [
      ...(tabs ? ['      for t in nav.tabs key=t.name:', '        for entry in t.stack key=entry.id:']
        : ['      for entry in stack(nav) key=entry.id:']),
      ...frame(tabs ? '          ' : '        ', 'entry'),
    ]),
    '', 'component Visit:', '  props:', '    name: string', '    param: string',
    `  state local = ${state.own ?? initial.own}`,
    '  derive label = `Visit ${name} ${param}: ${local}`',
    '  action touch:', '    local = 1 - local',
    '  view:', '    column:',
    '      text label testId="visit-label"',
    '      text `${local}` testId="state-own"',
    '      button press=touch testId="touch":', '        text "Visit state"',
    '', 'component Row:', '  props:', '    item: number', '    cart: string',
    '  derive label = `Row ${item} · ${cart}`',
    '  view:', '    text label testId=`member-${item}`',
  ];
  return source.join('\n') + '\n';
}

export function* schedules(f, seeds) {
  for (const url of f.entries) {
    yield {seed:`cold:${url}`, entry:url, steps:[]};
  }
  const at = (seed, steps) => ({seed, entry:'/', steps});
  if (f.source) {
    for (const open of f.homeActions.opens) for (const member of f.homeActions.members) {
      yield at(`member:${open}:${member}`, [press(open),browserBack,press(member)]);
    }
    return;
  }

  const actions = [open,back,edit,press('refuse'),press('add-0'),press('touch'),
    press('place'),start,press('stop'),finish,reload,
    ...f.trees.slice(1).map(t => press(`tab-${t.name}`)), ...(f.select ? [press('drop')] : [])];
  for (const action of actions) yield at(`single:${action.id ?? action.op}`, [action]);

  // Cross navigation with changes to visit and shared inputs. Each entry in a
  // family is also projected at every earlier checkpoint.
  for (const leave of [back,browserBack]) for (const intervening of [[],[edit],[press('touch')],[start,finish]]) {
    yield at(`return:${leave.id ?? leave.op}:${intervening.map(s=>s.id ?? s.op).join('+')}`,
      [open,...intervening,leave,forward,back,press('add-0')]);
  }
  for (const t of f.trees.slice(1)) {
    const switchTab = press(`tab-${t.name}`), home = press('tab-home');
    yield at(`tab:${t.name}`, [switchTab,open,open,home,press('add-0'),switchTab,back,home]);
    yield at(`scope:${t.name}`, [switchTab,edit,home]);
    yield at(`tab-history:${t.name}`, [open,switchTab,open,browserBack,browserBack,forward,forward,home]);
  }
  yield at('nested', [open,open,browserBack,browserBack,forward,forward,reload,back]);
  yield at('late', [start,open,back,finish,reload]);
  yield at('abort', [start,press('stop'),finish,press('refuse'),start,finish]);
  yield at('visit', [press('touch'),open,press('touch'),back,press('touch'),open,press('place')]);

  if (f.tabs === 2 && !f.retired) {
    for (const leave of [back,browserBack]) for (let i = 0; i < f.rows; i++) {
      yield at(`member:${leave.id ?? leave.op}:${i}`, [open,leave,press(`add-${i}`)]);
    }
  }
  const alphabet = [...actions.filter(action=>action.id !== 'place'),browserBack,forward,press(`add-${f.rows-1}`)];
  for (let i = 0; i < seeds; i++) {
    const rng = random(defaultSeeds[i] ?? i);
    const entry = f.entries[rng() % f.entries.length];
    yield {seed:`seed:${i}`,entry,steps:Array.from({length:1+i%8}, () => alphabet[rng() % alphabet.length])};
  }
}
