// Each input is a complete build-only route graph. The route paths in a
// generated-file case are filled from a discovery publication of that graph.
const axes = {
  derive: ['none', 'constant', 'difference', 'visit'],
  writes: [1, 2, 3],
  opening: ['counter', 'read-only'],
  draft: [false, true],
  navigate: ['forward', 'none', 'scheme'],
  name: ['detail', '__proto__', 'constructor', 'toString'],
  path: ['authored', 'generated'],
  viewport: ['none', 'pointer', 'width'],
  keyed: [false, true],
  arms: ['sibling', 'chain'],
  query: ['', '?a=b', '?_context'],
  routes: [2, 3],
};

function source({
  derive, writes, opening, draft, navigate, name, path, viewport, keyed, arms, routes,
}, generatedPath) {
  const last = routes === 3 && name === 'detail' ? 'later' : name;
  const detail = routes === 3 ? 'detail' : name;
  const third = routes === 3;
  const values = {
    constant: '4 / 2',
    difference: '1 / (count - answer)',
    visit: '1 / (top(nav).id > 1 ? answer : 1)',
  };
  const link = (dest, title) => [
    `        link href=path("${dest}") testId="link-${dest}":`,
    `          text "${title}"`,
  ];
  const when = route => `      ${arms === 'chain' && route !== 'home' ? 'elif' : 'if'} top(nav).name == "${route}":`;
  const page = route => `        text "${route} page" testId="page-${route}"`;
  const media = {
    pointer: 'viewport.pointer == "coarse"',
    width: 'viewport.width < 500',
  };
  return [
    'routes nav:',
    '  home "/" render=build:',
    `    ${detail} "${path === 'generated' && !third ? generatedPath ?? '/detail' : '/detail'}" render=build`,
    ...(third ? [`    ${last} "${path === 'generated' ? generatedPath ?? '/later' : '/later'}" render=build`] : []),
    ...(viewport !== 'none' ? [`type Screen = { ${viewport === 'pointer' ? 'pointer: string' : 'width: number'} }`] : []),
    'component Entry:',
    '  state count = 0',
    `  state answer = ${derive === 'visit' ? 1 : 2}`,
    ...(writes > 1 ? ['  state second = 0'] : []),
    ...(writes > 2 ? ['  state third = 0'] : []),
    ...(draft ? ['  state draft = ""', '  action edit(value: string):', '    draft = value'] : []),
    ...(derive !== 'none' ? [`  derive check = ${values[derive]}`] : []),
    ...(viewport !== 'none' ? ['  resource viewport = exactViewport() as shape Screen'] : []),
    '  action raise:',
    '    count = count + 1',
    ...(writes > 1 ? ['    second = 2'] : []),
    ...(writes > 2 ? ['    third = 3'] : []),
    '  action change:',
    `    answer = ${derive === 'visit' ? 0 : 1}`,
    ...(navigate !== 'none' ? ['  action follow(url: string):',
      ...(navigate === 'scheme' ? ['    setScheme("dark")'] : []),
      '    nav = go(nav, url)'] : []),
    '  view:',
    `    column${navigate === 'none' ? '' : ' navigationKey=top(nav).id.toString() navigate=follow'}:`,
    ...(keyed ? ['      for row in ["First", "Second"] key=row:', '        text row'] : []),
    when('home'), page('home'),
    '        text count.toString() testId="count"',
    ...(writes > 1 ? ['        text second.toString()'] : []),
    ...(writes > 2 ? ['        text third.toString()'] : []),
    ...(opening === 'counter' ? ['        button press=raise testId="raise":', '          text "Raise"'] : []),
    ...(path === 'generated' ? [] : link(detail, 'Details')),
    when(detail), page(detail),
    ...(path === 'generated' && !third ? [] : [
      ...(opening === 'read-only' && draft || derive === 'none' && !draft
        ? [] : ['        button press=change testId="change":', '          text answer.toString()']),
      ...(draft ? ['        input input=edit value=draft autocomplete="off" aria-label="Draft" testId="draft"',
        '        text draft testId="echo"'] : []),
      ...(viewport === 'none' ? [] : [
        `        box width=(${media[viewport]} ? "80px" : "30px") height=18 testId="box"`,
      ]),
      ...link(third ? last : 'home', third ? 'Continue' : 'Home'),
    ]),
    ...(third ? [when(last), page(last), ...link('home', 'Home')] : []),
  ].join('\n') + '\n';
}

export function* literalInputs() {
  const defaults = Object.fromEntries(Object.entries(axes).map(([key, values]) => [key, values[0]]));
  const specimens = [{}, ...Object.entries(axes).flatMap(([key, values]) => values.slice(1).map(value => ({[key]: value}))),
    {opening: 'read-only', draft: true},
    {routes: 3, name: '__proto__'},
    {routes: 3, name: 'constructor', keyed: true, draft: true, arms: 'chain'},
    {routes: 3, name: 'toString', viewport: 'pointer', query: '?a=b'},
    {writes: 2, navigate: 'none'},
    {writes: 3, navigate: 'none'},
    {derive: 'visit', routes: 3, draft: true},
    {derive: 'difference', writes: 2, keyed: true},
  ];
  for (const overrides of specimens) {
    const settings = {...defaults, ...overrides};
    const name = Object.entries(overrides).map(([key, value]) => `${key}=${value}`).join(',') || 'base';
    yield {
      name,
      settings,
      source: generatedPath => source(settings, generatedPath),
      routes: [
        {path: '/', name: 'home'},
        {path: '/detail', name: settings.routes === 3 ? 'detail' : settings.name},
        ...(settings.routes === 3 ? [{path: '/later', name: settings.name === 'detail' ? 'later' : settings.name}] : []),
      ],
    };
  }
}
