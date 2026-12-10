const axes = {
  home: ['counter', 'input', 'list', 'once', 'repeat', 'quiet'],
  read: ['none', 'top', 'derived-top', 'alias', 'search', 'fragment', 'stack', 'unused-stack', 'action-top'],
  write: ['none', 'home-push', 'detail-back', 'detail-push', 'detail-replace', 'detail-go'],
  link: ['both', 'href', 'navigate', 'neither', 'redirect'],
  derive: ['none', 'fixed', 'fixed-unused', 'division', 'division-unused', 'encode', 'encode-unused', 'encode-nested'],
  request: ['detail', 'all'],
};
const resourceOrigin = process.argv[2] ?? 'https://cold-entries.example';
const urlSource = [
  'routes nav:',
  '  home "/" render=build:',
  '    detail "/detail/:id" render=request',
  'type Reply = { label: string }',
  'source read(id: string) -> Reply:',
  `  url "${resourceOrigin}/test-resource/{id}"`,
  'component Entry:',
  '  derive route = top(nav)',
  '  derive detail = route.name == "detail"',
  '  derive id = detail ? route.params.id : ""',
  '  resource answer = read(id) when detail as shape Reply else empty()',
  '  action follow(url: string):',
  '    nav = go(nav, url)',
  '  view:',
  '    main navigationKey=`${top(nav).id}` navigate=follow:',
  '      if detail:',
  '        text answer.label testId="answer"',
  '      else:',
  '        link href="/detail/linked" testId="link":',
  '          text "Detail link"',
].join('\n') + '\n';

function app({home, read, write, link, derive, request, scroll, shallow}) {
  const writes = {
    'home-push': 'push(nav, "/detail")', 'detail-back': 'back(nav)',
    'detail-push': 'push(nav, "/other")', 'detail-replace': 'replace(nav, "/other")',
    'detail-go': 'go(nav, "/other")',
  };
  const active = home !== 'quiet' || derive !== 'none' || write === 'home-push' || read === 'action-top';
  const timer = ['once', 'repeat'].includes(home);
  const navigates = ['both', 'navigate', 'redirect'].includes(link);
  const requestAll = request === 'detail' ? ' render=build' : ' render=request';
  const observed = {
    top: 'top(nav).name', 'derived-top': 'routeName', alias: 'top(saved).name',
    search: 'searchParam(top(nav), "q")', fragment: 'fragment(top(nav))', stack: 'stack(nav).length',
  }[read];
  const failure = derive.startsWith('fixed') ? 'count.toFixed(2)' :
    derive.startsWith('division') ? '1 / count' : '`${count.toFixed(2)} ${encodeRouteSegment(slug)}`';
  const rows = [
    'routes nav:', `  home "/"${requestAll}:`, '    detail "/detail" render=request',
    ...(request === 'all-two' ? [] : [`    other "/other"${requestAll}`]),
    'component Entry:',
    ...(active ? ['  state count = 1'] : []),
    ...(home === 'input' || read === 'action-top' ? ['  state draft = "declared"'] : []),
    ...(derive.startsWith('encode') ? ['  state slug = "ok"', '  derive shownSlug = slug'] : []),
    ...(read === 'derived-top' ? ['  derive routeName = top(nav).name'] : []),
    ...(read === 'alias' ? ['  derive saved = nav'] : []),
    ...(read === 'unused-stack' ? ['  derive unusedDepth = count / stack(nav).length'] : []),
    ...(derive !== 'none' ? [`  derive result = ${failure}`] : []),
    ...(derive === 'encode-nested' ? ['  derive nested = result'] : []),
    ...(timer ? [
      '  state armed = false', '  state ticks = 0', '  action tick:', '    ticks = ticks + 1',
      `  task ticking when ${home === 'once' ? 'armed' : 'armed && ticks < 3'}:`,
      `    ${home === 'once' ? 'after' : 'every'}(180, tick)`,
    ] : []),
    ...(active ? [
      '  action pressHome:', `    count = ${derive.startsWith('division') ? 0 : 2}`,
      ...(timer ? ['    armed = true'] : []),
      ...(derive.startsWith('encode') ? ['    slug = "/"'] : []),
      ...(read === 'action-top' ? ['    draft = top(nav).name'] : []),
      ...(write === 'home-push' ? [`    nav = ${writes[write]}`] : []),
    ] : []),
    ...(home === 'input' ? ['  action edit(value: string):', '    draft = value'] : []),
    ...(write.startsWith('detail-') ? ['  action pressDetail:', `    nav = ${writes[write]}`] : []),
    ...(navigates ? [
      '  action follow(url: string):', `    nav = go(nav, ${link === 'redirect' ? '"/other"' : 'url'})`,
    ] : []),
    '  view:',
    navigates ? '    main navigationKey=`${top(nav).id}` navigate=follow:' : '    main:',
    '      if top(nav).name == "home":', '        text "Home" testId="view"',
    ...(active ? ['        text `${count}` testId="count"', '        button press=pressHome testId="press":', '          text "Press"'] : []),
    ...(observed ? [`        text \`\${count} \${${observed}}\` testId="router-read"`] : []),
    ...(home === 'input' ? ['        input value=draft input=edit aria-label="Draft" testId="draft"'] : []),
    ...(read === 'action-top' ? ['        text draft testId="label"'] : []),
    ...(home === 'list' ? ['        for row in range(count) key=row:', '          text `${row}`'] : []),
    ...(derive !== 'none' && !derive.endsWith('unused') ? [`        text \`\${${derive === 'encode-nested' ? 'nested' : 'result'}}\` testId="derive"`] : []),
    ...(derive.startsWith('encode') ? ['        text shownSlug testId="slug"'] : []),
    ...(['both', 'href', 'redirect'].includes(link) ? ['        link href="/detail" testId="link":', '          text "Detail link"'] : []),
    ...(scroll ? ['        text "End" height=1800 min-height=1800'] : []),
    '      else:', '        if top(nav).name == "detail":', '          text "Detail" testId="view"',
    ...(shallow ? [] : ['          text `${stack(nav).length}` testId="depth"']),
    ...(write.startsWith('detail-') ? ['          button press=pressDetail testId="detail-press":', '            text "Detail press"'] : []),
    '        else:', '          text "Other" testId="view"',
    ...(timer ? ['      text `${ticks}` testId="ticks"'] : []),
  ];
  return rows.join('\n') + '\n';
}

const defaults = {home:'counter', read:'none', write:'none', link:'both', derive:'none', request:'detail'};
const cases = new Map();
function add(selection, finding) {
  const selected = {...defaults, ...selection};
  const key = JSON.stringify(selected);
  const existing = cases.get(key);
  if (existing) { if (finding) existing.findings.push(finding); return; }
  cases.set(key, {axes:selected, findings:finding ? [finding] : [], source:app(selected)});
}
add({}, 'A5');
add({write:'home-push', link:'neither'}, 'A2');
add({home:'input', read:'alias'}, 'A3');
add({read:'action-top'}, 'A3');
add({derive:'encode-unused'}, 'A4');
add({link:'redirect'}, 'A6');
add({home:'once'}, 'A7');
add({write:'detail-back', request:'all-two'}, 'B1');
add({write:'detail-push', request:'all'}, 'B1');
add({read:'search', write:'detail-back'}, 'B2');
add({read:'fragment', write:'detail-back'}, 'B2');
add({read:'top', link:'neither'}, 'B2');
for (const home of axes.home) add({home});
for (const read of axes.read) add({read});
for (const write of axes.write) add({write});
for (const link of axes.link) add({link});
for (const derive of axes.derive) add({derive});
for (const request of axes.request) add({request});

// Draw composite cases from the product. The one-axis sweeps above are exhaustive.
let seed = 1172011;
const choose = values => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return values[Math.floor(seed * values.length / 2 ** 32)];
};
while (cases.size < 48) {
  const selection = Object.fromEntries(Object.entries(axes).map(([axis, values]) => [axis, choose(values)]));
  if (selection.home === 'quiet' && selection.read !== 'none') continue;
  if (selection.write === 'home-push' && ['once', 'repeat'].includes(selection.home)) continue;
  if (selection.home === 'list' && selection.link === 'href' && selection.write === 'detail-back') continue;
  add(selection);
}
const coldWitnesses = [
  {home:'counter'}, {home:'input'}, {home:'counter', scroll:true},
].map(selection => {
  const axes = {...defaults, ...selection, shallow:true};
  return {axes, findings:['cold before per-document selection'], source:app(axes)};
});
console.log(JSON.stringify([...cases.values(), ...coldWitnesses, {
  axes: {request:'url-source'}, findings:[], source:urlSource,
}]));
