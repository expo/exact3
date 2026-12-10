import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { site } from '../routed-turn-differential/browser.mjs';
import { runner } from '../routed-turn-differential/run.mjs';

const buttons = operations => Object.keys(operations).map(id =>
  `      button press=${id} testId="${id}":\n        text "${id}"`).join('\n');
const actions = operations => Object.entries(operations).map(([id, body]) =>
  `  action ${id}:\n    ${body}`).join('\n');

const moves = {
  checkout: 'nav = push(nav, "/checkout")',
  pay: 'nav = push(nav, "/pay")',
  receipt: 'nav = push(nav, "/receipt")',
  list: 'nav = replace(nav, "/list")',
  account: 'nav = replace(nav, "/account")',
  home: 'nav = go(nav, "/")',
  returnCheckout: 'nav = go(nav, "/checkout")',
  item: 'nav = push(nav, "/item/new")',
  draft: 'nav = open(nav, "/draft")',
  a: 'nav = push(nav, "/a")',
  b: 'nav = push(nav, "/b")',
  c: 'nav = push(nav, "/c")',
  pa: 'nav = push(nav, "/p/a")',
  openPa: 'nav = open(nav, "/p/a")',
  replacePa: 'nav = replace(nav, "/p/a")',
  openC: 'nav = open(nav, "/c")',
  openMore: 'nav = open(nav, "/a/more")',
};
const routes = `    checkout "/checkout"
    pay "/pay"
    receipt "/receipt"
    list "/list"
    account "/account"
    item "/item/:id"
    draft "/draft"
    a "/a":
      more "/a/more"
    b "/b"
    c "/c"
    parent "/p":
      child "/p/a"`;
const resource = `type Item = { title: string }
source read(id: string) -> Item:
  url "https://routes.example/items/{id}"`;
const sleeping = '  resource itemData = read("item") when false as shape Item else empty()';
const pushNext = 'nav = push(nav, path("item", top(nav).id))';
const scalarMoves = {...moves, setCheckout:'count = 11', setList:'count = 73',
  setFirst:'count = 17', setLast:'count = 42', more:pushNext};
const links = `      link href="/a" testId="linkA":
        text "Open A"
      link href="/p/a" testId="linkPa":
        text "Open child"
      link href="/p" testId="linkP":
        text "Open parent"`;
export const scalar = `routes nav:
  home "/":
${routes}
${resource}
component Screen:
${sleeping}
  state count = 0
${actions(scalarMoves)}
  view:
    column:
      text top(nav).name testId="name"
      text top(nav).params.id testId="param"
      text \`${'${count}'}\` testId="count"
${buttons(scalarMoves)}
${links}
`;
export const pushOnly = `routes nav:
  home "/":
    item "/item/:id"
component Pushes:
  state count = 0
  action more:
    nav = push(nav, path("item", top(nav).id))
  action setFirst:
    count = 17
  view:
    column:
      text top(nav).name testId="name"
      text \`\${count}\` testId="count"
      button press=more testId="more":
        text "Push"
      button press=setFirst testId="setFirst":
        text "Edit"
`;
const mountedMoves = {
  ...moves,
  back:'nav = back(nav)',
  more:pushNext,
};
const draft = `component Draft:
  state draft = ""
  action edit(value: string):
    draft = value
  view:
    input value=draft input=edit aria-label="Draft" testId="draft-field"
`;
export const mounted = `routes nav:
  home "/":
${routes}
${resource}
component Screen:
${sleeping}
${actions(mountedMoves)}
  view:
    column:
      text top(nav).name testId="name"
${buttons(mountedMoves)}
${links}
      for entry in stack(nav) key=entry.id:
        column navigationKey=\`${'${entry.id}'}\`:
          text entry.url testId="mounted"
          if entry.name == "draft":
            Draft()
${draft}
`;
const tabMoves = {
  otherTab: 'nav = select(nav, "other")',
  homeTab: 'nav = select(nav, "home")',
  item: moves.item,
  dialog: 'nav = push(nav, "/dialog")',
  pushOther: 'nav = push(nav, "/other")',
  b: moves.b,
  pushDraft: 'nav = push(nav, "/draft")',
  back: mountedMoves.back,
};
export const tabs = `routes nav:
  tab home "/":
    draft "/draft"
    b "/b"
  tab other "/other":
    item "/item/:id"
    dialog "/dialog"
component Screen:
${actions(tabMoves)}
  view:
    column:
      text top(nav).name testId="name"
${buttons(tabMoves)}
      for tab in nav.tabs key=tab.name:
        for visit in tab.stack key=visit.id:
          column navigationKey=\`\${visit.id}\`:
            if visit.name == "draft":
              Draft()
${draft}
`;

const cases = {
  'replaced checkout stays retired': ['mounted', async ({click, jump, check}) => {
    await click('checkout', 'receipt');
    await jump(1);
    await click('list', 'back');
    await jump(2);
    await click('back');
    await check(['/'], 0, ['/', '/list', '/receipt'], {name:'home', mounted:['/']});
  }],
  'replacement leaves the document root value in place': ['scalar', async ({click, jump, check}) => {
    await click('checkout', 'setCheckout', 'receipt');
    await jump(1);
    await click('list', 'setList', 'home');
    await jump(2);
    await click('returnCheckout');
    await check(['/', '/receipt', '/checkout'], 3, ['/', '/list', '/receipt', '/checkout'], {count:73});
  }],
  'draft stays mounted through Back and Forward': ['mounted', async ({click, jump, check, type}) => {
    await click('item', 'pay', 'draft');
    await type('draft-field', 'kept draft');
    await jump(1);
    await jump(2);
    await check(['/', '/draft'], 2, ['/', '/item/new', '/draft'], {draft:'kept draft', mounted:['/', '/draft']});
  }],
  'an older entry resolves the current name and captures': ['scalar', async ({click, change, jump, check, reload}) => {
    await click('item');
    await change(`state.router.stack.at(-1).splice(1, 4, 'legacyItem', '/item/new', 'home', ['old', 'new']);`);
    await jump(0);
    await reload();
    await jump(1);
    await check(['/', '/item/new'], 1, ['/', '/item/new'], {name:'item', param:'new', count:0});
  }],
  'a discontinued tab cannot supply the root': ['scalar', async ({click, change, jump, check}) => {
    await click('item');
    await change(`state.router.tab='other';state.router.stack[0].splice(0, 4, 1000, 'other', '/other', 'other');`);
    await jump(0);
    await jump(1);
    await click('home');
    await check(['/'], 0, ['/', '/item/new'], {count:0});
  }],
  'replacement does not acquire its predecessor payment': ['mounted', async ({click, jump, check}) => {
    await click('checkout', 'pay', 'receipt');
    await jump(1);
    await click('account');
    await jump(3);
    await click('back');
    await check(['/', '/account'], 1, ['/', '/account', '/pay', '/receipt'], {name:'account', mounted:['/', '/account']});
  }],
  'the saved tab is selected before URL fallback': ['tabs', async ({click, change, jump, check}, variant) => {
    await click('otherTab', 'item');
    await change(variant === 'older scope'
      ? "state.scope+=':older';"
      : "state.router.stack.at(-1)[2]='/item/old';");
    await click('dialog', 'homeTab');
    await jump(2);
    await check(['/other', '/item/new'], 2, ['/', '/other', '/item/new', '/dialog', '/'], {tab:'other'});
    await click('back');
    await check(['/other'], 1, ['/', '/other', '/item/new', '/dialog', '/'], {tab:'other'});
  }, ['older scope', 'mismatched URL']],
  'a long jump mounts only the destination': ['mounted', async ({click, jump, check}) => {
    // Chromium retains at most 50 entries on this carrier. The hostless leg uses 64.
    const count = 48;
    const history = ['/', ...Array.from({length:count}, (_, i) => `/item/${i}`)];
    await click(...Array(count).fill('more'));
    await jump(0);
    await jump(count);
    await check(['/', history.at(-1)], count, history, {mounted:['/', history.at(-1)]});
  }],
  'replayed tab switches keep one draft visit': ['tabs', async ({click, jump, check, type}) => {
    await click('pushDraft');
    for (let i = 0; i < 10; i++) await click('otherTab', 'homeTab');
    const history = ['/', '/draft', ...Array.from({length:10}, () => ['/other', '/draft']).flat()];
    await jump(0);
    await jump(1);
    await type('draft-field', 'kept draft');
    for (let i = 2; i < history.length; i++) await jump(i);
    await check(['/', '/draft'], 21, history, {name:'draft', tab:'home', draft:'kept draft'});
    await click('back');
    await check(['/'], 0, history, {name:'home', tab:'home'});
  }],
  'a replayed routed link preserves its original pop': ['scalar', async ({click, jump, check, reload}) => {
    const history = ['/', '/a', '/b', '/a'];
    await click('a', 'setFirst', 'b', 'linkA', 'setLast');
    await check(['/', '/a'], 3, history, {count:42});
    await jump(0);
    await jump(1);
    await check(['/', '/a'], 1, history, {count:42});
    await reload();
    await jump(3);
    await check(['/', '/a'], 3, history, {count:0});
    await click('home');
    await check(['/'], 0, history, {count:0});
  }],
  'an app Back after a replayed routed link reaches the root': ['mounted', async ({click, jump, check, reload}) => {
    const history = ['/', '/a', '/b', '/a'];
    await click('a', 'b', 'linkA');
    await jump(0);
    await jump(1);
    await reload();
    await jump(3);
    await check(['/', '/a'], 3, history, {mounted:['/', '/a']});
    await click('back');
    await check(['/'], 0, history, {mounted:['/']});
  }],
  'a discontinued saved tab can resolve a live visit on another tab': ['tabs', async ({click, change, jump, check}) => {
    await click('pushDraft', 'otherTab', 'homeTab');
    await change("state.router.tab='discontinued';");
    await jump(2);
    await jump(3);
    await check(['/', '/draft'], 3, ['/', '/draft', '/other', '/draft'], {name:'draft', tab:'home'});
  }],
  'an entry written by app Back replays as a return': ['mounted', async ({click, jump, check}) => {
    const history = ['/', '/a', '/a'];
    await click('a', 'b', 'openC', 'openMore', 'back');
    await check(['/', '/a'], 2, history, {mounted:['/', '/a']});
    await jump(0);
    await jump(1);
    await jump(2);
    await check(['/', '/a'], 2, history, {mounted:['/', '/a']});
    await click('back');
    await check(['/'], 0, history, {mounted:['/']});
  }],
  'a forward URL shared with another tab stays in Home': ['tabs', async ({click, jump, check}) => {
    const history = ['/', '/other', '/b', '/other'];
    await click('pushOther', 'b', 'pushOther');
    await jump(2);
    await jump(3);
    await check(['/', '/other', '/b', '/other'], 3, history, {name:'other', tab:'home'});
    await click('back');
    await check(['/', '/other', '/b'], 2, history, {name:'b', tab:'home'});
  }],
  'a popped link reuses a replacement visit at its URL': ['mounted', async ({click, jump, check, evaluate}) => {
    const history = ['/', '/b', '/p/a', '/c', '/p/a', '/p/a'];
    const top = () => evaluate('navigation.currentEntry.getState().router.stack.at(-1)[0]');
    await click('b', 'pa');
    const pushed = await top();
    await click('c', 'linkPa');
    assert.equal(await top(), pushed);
    await check(['/', '/b', '/p/a'], 4, history.slice(0, 5), {name:'child', mounted:['/', '/b', '/p/a']});
    await click('openPa', 'linkP', 'replacePa');
    const replacement = await top();
    assert.notEqual(replacement, pushed);
    await jump(2);
    assert.equal(await top(), replacement);
    await check(['/', '/p/a'], 2, history, {name:'child', mounted:['/', '/p/a']});
    await jump(4);
    assert.equal(await top(), replacement);
    await check(['/', '/p/a'], 4, history, {name:'child', mounted:['/', '/p/a']});
    await click('back');
    await check(['/'], 0, history, {name:'home', mounted:['/']});
  }],
  'a null saved ancestor leaves the stamped destination usable': ['scalar', async ({click, change, jump, check}) => {
    await click('a', 'setFirst');
    await change("state.router.stack[0]=null;");
    await jump(0);
    await jump(1);
    await check(['/', '/a'], 1, ['/', '/a'], {name:'a', count:17});
  }],
};

export function forwardFallbackTests({test, tab, afterAll}) {
  let root, host, ready;
  async function publish() {
    root = await mkdtemp(join(tmpdir(), 'exact-forward-fallback-'));
    await runner(root, Object.entries({scalar, mounted, tabs}).map(([id, source]) => ({
      id, source, entries:['/'],
    })));
    host = site(root);
  }
  afterAll(async () => {
    host?.close();
    if (root) await rm(root, {recursive:true, force:true});
  });
  for (const mode of ['development', 'release']) for (const [name, [fixture, journey, variants = ['']]] of Object.entries(cases)) {
    for (const variant of variants) {
      const nameFor = suffix => `Forward fallback ${name}${suffix} (${[mode, variant].filter(Boolean).join(', ')})`;
      test(nameFor(''), async () => {
        await (ready ??= publish());
        const page = await tab();
        const served = host.open({fixture, mode, entry:'/'});
        const evaluate = source => page.evaluate(source);
        const click = async (...ids) => {
          for (const id of ids) {
            await evaluate(`document.querySelector('[data-testid=${id}]').click()`);
            await evaluate('new Promise(resolve => requestAnimationFrame(resolve))');
          }
        };
        const type = async (id, text) => {
          await evaluate(`document.querySelector('[data-testid=${id}]').focus()`);
          await page.call('Input.insertText', {text});
        };
        const jump = index => evaluate(`navigation.traverseTo(navigation.entries()[${index}].key).finished`);
        const change = body => evaluate(`(() => {
          const state=navigation.currentEntry.getState();
          ${body}
          navigation.updateCurrentEntry({state});
        })()`);
        const check = async (stack, index, history, values) => {
          assert.deepEqual(page.errors(), []);
          const actual = await evaluate(`(() => {
            const entry = navigation.currentEntry;
            const router = entry.getState().router;
            const text = id => document.querySelector('[data-testid='+id+']')?.textContent;
            return {
              stack:router.stack.map(visit=>visit[2]), index:entry.index,
              history:navigation.entries().map(row=>new URL(row.url).pathname), length:window.history.length,
              values:{
                name:text('name'), count:text('count')===undefined?undefined:Number(text('count')), param:text('param'),
                tab:router.tab,
                draft:[...document.querySelectorAll('[data-testid=draft-field]')]
                  .find(node=>!node.closest('[inert],[hidden]'))?.value,
                mounted:[...document.querySelectorAll('[data-testid=mounted]')].map(node=>node.textContent),
              },
            };
          })()`);
          actual.values = Object.fromEntries(Object.keys(values).map(key => [key, actual.values[key]]));
          assert.deepEqual(actual, {stack, index, history, length:history.length, values});
        };
        try {
          await page.navigate(served.url);
          await page.call('Page.resetNavigationHistory');
          await journey({click, jump, check, change, evaluate, type, reload:() => page.reload()}, variant);
        } finally {
          await page.close();
          served.close();
        }
      }, 180_000);
    }
  }
}
