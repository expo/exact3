import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'bun:test';
import { command, passed } from './web-browser.mjs';

const appSource = children => 'component App:\n  view:\n    column:\n' + children.join('');

async function withApp(source, body) {
  const app = mkdtempSync(join(tmpdir(), 'selection-engine-'));
  const write = (text, file = 'app.contract') => {
    const path = join(app, file);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text);
  };
  const call = (...args) => command(app, process.env, ...args);
  try {
    write(source);
    write('{"name":"Selection","contractEdition":"slate-1","app":{"id":"dev.exact.selection","name":"Selection"}}', 'app.json');
    await body((...args) => call(...args).then(passed), write, call);
  } finally {
    await call('close');
    rmSync(app, { recursive: true, force: true });
  }
}

for (const identified of [false, true]) {
  const line = name => '      text("' + name + '"' + (identified ? ', testId="' + name + '"' : '') + ')\n';
  const [a, b, c, x] = ['A', 'B', 'C', 'X'].map(line);
  const cases = [
    ['deleting B', [a, c], false],
    ['inserting before B', [a, x, b, c], identified],
  ];
  if (identified) cases.push(
    ['duplicating the literal id', [a, b, c, '      if false:\n  ' + b], false],
    ['changing the element kind', [a, '      h1("B", testId="B")\n', c], false],
  );
  for (const [edit, changed, follows] of cases) {
    test(edit + ' preserves authored selection with ' + (identified ? 'literal ids' : 'node numbers'), async () => {
      await withApp(appSource([a, b, c]), async (run, write) => {
        await run('open', '/');
        const target = identified ? 'B' : 'node ' + (await run('lookup', 'app.contract:5')).nodes[0].node;
        const picked = await run('select', target);
        write(appSource(changed));
        await run('reopen', picked.checkpoint);
        const current = (await run('show')).selection;
        if (follows) {
          assert.equal(current.node.test_id, 'B');
          assert.match(appSource(changed).slice(current.place.start, current.place.end), /text\("B"/);
        } else {
          assert.equal(current.reason, 'selection.stale', JSON.stringify(current));
          assert.notEqual(current.from_revision, current.to_revision);
          assert.equal(current.file, picked.selection.place.file);
        }
      });
    });
  }
}

test('inspect refuses ranges from an imported file changed since publication', async () => {
  const root = 'use { Part } from "./part.contract"\ncomponent App:\n  view:\n    Part()\n';
  const part = 'component Part:\n  view:\n    column:\n';
  const a = '      text("a", testId="a")\n', b = '      text("b", testId="b")\n';
  await withApp(root, async (run, write, call) => {
    write(part + a + b, 'part.contract');
    await run('open', '/');
    const selected = await run('select', 'a');
    assert.match((await run('inspect')).text, /text\("a"/);
    assert.match((await run('inspect', 'a')).text, /text\("a"/);
    write(part + b + a, 'part.contract');
    for (const target of [[], ['a']]) {
      const { answer } = await call('inspect', ...target);
      assert.notEqual(answer.verdict, 'pass', JSON.stringify(answer.result));
      assert.match(answer.findings[0].message, /part\.contract.*reopen/i);
      assert.equal(answer.result.checkpoint, selected.checkpoint);
    }
    await run('reopen', selected.checkpoint);
    assert.match((await run('inspect')).text, /text\("a"/);
    assert.notEqual((await run('show')).selection.source_revision, selected.selection.source_revision);
  });
});

test('a later selection does not rewrite the recorded open checkpoint', async () => {
  await withApp(appSource(['      text("A", testId="a")\n']), async run => {
    const opened = await run('open', '/');
    const before = await run('record', opened.checkpoint);
    assert.equal(before.turns.length, 1);
    assert.equal(before.turns[0].checkpoint, opened.checkpoint);
    const picked = await run('select', 'a');
    assert.notEqual(picked.checkpoint, opened.checkpoint);
    const after = await run('record', opened.checkpoint);
    assert.equal(after.checkpoint, picked.checkpoint);
    assert.deepEqual(after.turns, before.turns);
  });
});

test('button shorthand selects the authored button rather than its generated text', async () => {
  await withApp(appSource(['      button("Shorthand", testId="shorthand")\n']), async run => {
    await run('open', '/');
    const picked = await run('select', 'shorthand');
    assert.equal(picked.selection.node.test_id, 'shorthand');
    assert.deepEqual((await run('show')).selection, picked.selection);
  });
});

for (const [specifier, directory] of [
  ['part-pack', 'node_modules/part-pack'],
  ['./vendor/part-pack/part.contract', 'vendor/part-pack'],
]) {
  test('inspect follows the public file identity for ' + specifier, async () => {
    const root = 'use { Part } from "' + specifier + '"\ncomponent App:\n  view:\n    Part()\n';
    await withApp(root, async (run, write) => {
      write('{"name":"part-pack","version":"1.0.0","exports":{".":"./part.contract"}}', directory + '/package.json');
      write('component Part:\n  view:\n    text("Pack", testId="pack")\n', directory + '/part.contract');
      await run('open', '/');
      const selected = (await run('select', 'pack')).selection;
      assert.equal(selected.place.file, 'part-pack/part.contract');
      assert.match((await run('inspect')).text, /text\("Pack"/);
    });
  });
}

test('the engine refuses an imported write without moving the selection', async () => {
  const root = 'use { Part } from "./part.contract"\ncomponent App:\n  view:\n    Part()\n';
  await withApp(root, async (run, write, call) => {
    write('component Part:\n  view:\n    text("Imported", testId="imported")\n', 'part.contract');
    await run('open', '/');
    const picked = await run('select', 'imported');
    const { answer } = await call('set-style', 'imported', '--property', 'opacity', '--value', '0.5');
    assert.notEqual(answer.verdict, 'pass');
    assert.match(answer.findings[0].message, /declaration is in part\.contract.*replay/);
    const current = await run('show');
    assert.equal(current.checkpoint, picked.checkpoint);
    assert.deepEqual(current.selection, picked.selection);
    assert.equal(picked.selection.place.file, 'part.contract');
    assert.match((await run('inspect')).text, /text\("Imported", testId="imported"\)$/);
  });
});
