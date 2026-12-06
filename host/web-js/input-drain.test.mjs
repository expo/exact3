import { afterAll, beforeAll, expect, test } from 'bun:test';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { suiteBrowser } from '../../tools/browser/launch.mjs';

const modes = ['development', 'release'];
const arrivalBudget = 4096;
const alarmInterface = {
  kind: 'interface', name: '@fixture/alarm', version: '1.0.0', grants: [],
  shapes: { Alarm: { tag: 'string', fired: 'bool' } },
  names: [
    { source: 'alarms', live: true, answers: 'Alarm[]', substitute: { listed: { state: 'alarms', fields: ['tag', 'fired'] } } },
    { send: 'setAlarm', permission: 'none', options: { tag: 'string', duration: 'number' }, answers: null,
      substitute: { list: { state: 'alarms', key: 'tag', scope: 'app',
        due: { after: 'duration', into: 'at', as: { after: { fired: false } }, fires: { fired: true } } } } },
    { send: 'holdAlarm', answers: 'bool' },
    { event: 'pulse', on: 'root', raised: 'wake', args: ['string'], hold: 2, budget: 1000 },
  ],
};
const alarmSource = `
use alarms, setAlarm, holdAlarm, pulse, Alarm from "@fixture/alarm"
component App
  resource scheduled = alarms() as shape Alarm[]
  state presses = 0
  state heard = ""
  mutation held as shape bool
  action schedule
    setAlarm(tag="one", duration=20)
  action inspect
    presses = presses + 1
  action wake(tag: string)
    heard = tag
    send held = holdAlarm()
  view
    column pulse=wake
      button "Schedule" press=schedule testId="schedule"
      button "Inspect" press=inspect testId="inspect"
      text presses.toString() testId="presses"
      text heard testId="heard"
      text scheduled.slice(0, 1).filter(a => a.fired).length.toString() testId="fired"
`;
const alarmImplementation = `
export function implementation({ declared, wakes }) {
  let release;
  globalThis.alarmFixture = { wake: () => wakes.raise('pulse', ['clock']), release: () => release(true) };
  return {
    setAlarm: args => declared('setAlarm', args),
    alarms: args => declared('alarms', args),
    holdAlarm: () => new Promise(resolve => { release = resolve; alarmFixture.waiting = true; }),
  };
}
`;
const midiSource = `
shape Sent
  data: number[]
shape MIDI
  sent: Sent[]
component App
  resource midi = exactMIDI() as shape MIDI
  state hits = 0
  action send
    sendMIDI("", [144, 60, 100], at=performanceNow() + 20)
  action hit
    hits = hits + 1
  view
    column
      button "Send" press=send testId="send"
      if midi.sent.length == 0
        button "Original" press=hit testId="original"
      text midi.sent.length.toString() testId="messages"
      text hits.toString() testId="hits"
`;
const hatchSource = `
component App
  state hits = 0
  action hit
    hits = hits + 1
  view
    column hatch="clock"
      button "Original" press=hit testId="original"
      text hits.toString() testId="hits"
`;
const source = `
routes nav
  home "/"
    item "/item/:id"

keyframes leave
  to opacity=0

component App
  state mode = ""
  state id = ""
  state ready = false
  state copied = false
  state refused = 0
  state shown = true
  state target = "old"
  state hits = 0
  state limit = 0
  state replies = 0
  state restarts = 0
  state shared = true
  state nested = false
  state late = false
  state outerSawLate = false
  state nestedSawOuter = false
  state nestedSawLate = false
  state typed = ""
  state focusedField = true
  state focusouts = 0
  resource loaded = answer() as shape bool
  mutation saved as shape bool then bad
  mutation firstReply as shape bool then repliedFirst
  mutation secondReply as shape bool then repliedSecond
  action arm(value: string)
    mode = value
  action bad
    refused = refused + 1
    nav = push(nav, path("item", id))
  action sendFirst
    send saved = answer()
  action settle
    ready = true
  action remove
    shown = false
  action retireShared
    shared = false
  action focusField
    focus("field")
  action markLate
    late = true
  action outer
    nested = true
    outerSawLate = late
  action focused
    nestedSawOuter = nested
    nestedSawLate = late
  action edit(v: string)
    typed = v
  action picked(event: InputEvent)
    copied = ready
  action retireFocused
    focusedField = false
  action left
    focusouts = focusouts + 1
  action rename
    target = "renamed"
  action copy
    copied = ready
  action press
    hits = hits + 1
  action armCycle(n: number)
    limit = n
  action repliedFirst
    let next = replies + 1
    replies = next
    if limit != 0 && (limit < 0 || next < limit)
      send secondReply = answer()
  action repliedSecond
    let next = replies + 1
    replies = next
    if limit != 0 && (limit < 0 || next < limit)
      send firstReply = answer()
  action restart
    restarts = restarts + 1
    send firstReply = answer()
  action finish
    limit = 0
    hits = hits + 1
  task first when mode == "ready"
    after(1, sendFirst)
  task second when mode == "ready"
    after(1, settle)
  task removing when mode == "remove" key=mode
    change(remove)
  task retiring when mode == "leave" key=mode
    change(remove)
  task renaming when mode == "rename" key=mode
    change(rename)
  task cycling when limit != 0 key=limit
    change(restart)
  task sharedRemoval when mode == "shared" key=mode
    change(retireShared)
  task focusField when mode == "focus"
    after(1, focusField)
  task late when mode == "focus"
    after(30, markLate)
  view
    column hatch="clock"
      text loaded.toString() testId="loaded"
      button "Arm timers" press=arm("ready") testId="arm-ready"
      button "Arm removal" press=arm("remove") testId="arm-remove"
      button "Arm exit" press=arm("leave") testId="arm-leave"
      button "Arm rename" press=arm("rename") testId="arm-rename"
      button "Arm shared removal" press=arm("shared") testId="arm-shared"
      button "Arm focus" press=arm("focus") testId="arm-focus"
      button "Outer" press=outer testId="outer"
      button "Copy" press=copy testId="copy"
      button "Short cycle" press=armCycle(2) testId="cycle-2"
      button "Long cycle" press=armCycle(16) testId="cycle-16"
      button "At budget" press=armCycle(4095) testId="cycle-4095"
      button "Over budget" press=armCycle(4097) testId="cycle-4097"
      button "Endless cycle" press=armCycle(-1) testId="cycle--1"
      button "Finish" press=finish testId="finish"
      if shown
        button "Original" press=press testId=target -exact-exit-animation=(mode == "leave" ? "leave 1s linear both" : "none")
        input id="field" aria-label="Field" testId="field" input=edit change=edit keydown=edit focus=focused
      else
        button "Replacement" press=press testId="old"
      if shared
        button "Flight" press=press testId="flight" sharedElement="flight" -exact-layout-transition="100ms linear"
      else
        text "Landed" testId="landed" sharedElement="flight" -exact-layout-transition="100ms linear"
      if focusedField
        input aria-label="Retiring field" testId="retiring" blur=retireFocused focusout=left
      textarea aria-label="Selection" testId="selection" select=picked
      textarea aria-label="Markdown" testId="markdown" markup="markdown" input=edit
      text ready.toString() testId="ready"
      text copied.toString() testId="copied"
      text refused.toString() testId="refused"
      text hits.toString() testId="hits"
      text replies.toString() testId="replies"
      text restarts.toString() testId="restarts"
      text typed testId="typed"
      text outerSawLate.toString() testId="outer-late"
      text nestedSawOuter.toString() testId="nested-outer"
      text nestedSawLate.toString() testId="nested-late"
      text focusouts.toString() testId="focusouts"
      text "globalThis.__exactInputDrain" testId="authored"
`;

let dir, browser;
const servers = new Map();
async function publish(app, fixture, mode) {
  const out = join(app, mode);
  const build = Bun.spawn([process.execPath, 'host/web-js/build.mjs', app, '--out', out, '--render', 'none',
    mode === 'release' ? '--production' : '--dev'], { stdout: 'inherit', stderr: 'inherit' });
  expect(await build.exited, `${fixture} ${mode} publication`).toBe(0);
  servers.set(`${fixture}/${mode}`, Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
    const path = new URL(request.url).pathname;
    return new Response(Bun.file(join(out, path === '/' ? 'index.html' : path)));
  } }));
}

beforeAll(async () => {
  dir = mkdtempSync(join(tmpdir(), 'exact-input-drain-'));
  const root = resolve(import.meta.dir, '../..');
  const logic = join(dir, 'logic');
  mkdirSync(join(logic, 'src'), { recursive: true });
  copyFileSync(join(root, 'Cargo.lock'), join(logic, 'Cargo.lock'));
  writeFileSync(join(logic, 'Cargo.toml'), `
[package]
name = "input-drain"
version = "0.1.0"
edition = "2021"
[lib]
crate-type = ["cdylib"]
[dependencies]
exact-logic-abi = { path = ${JSON.stringify(join(root, 'logic/abi'))} }
exact-runner = { path = ${JSON.stringify(join(root, 'runner'))} }
[patch.crates-io]
taffy = { path = ${JSON.stringify(join(root, 'vendor/taffy'))} }
`);
  writeFileSync(join(logic, 'src/lib.rs'), `
use exact_runner::{DataError, DataSource, Value};
struct Reply;
impl DataSource for Reply {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        match source {
            "answer" => Ok(Value::Bool(true)),
            _ => Err(DataError::UnknownSource(source.into())),
        }
    }
}
exact_logic_abi::export!(Reply, Reply);
`);
  writeFileSync(join(dir, 'app.json'), JSON.stringify({
    name: 'Input drain', app: { id: 'test.input-drain', name: 'Input drain' },
    hatches: ['clock'],
    rust: { module: { package: 'input-drain' } },
  }));
  writeFileSync(join(dir, 'app.contract'), source);
  for (const [fixture, program] of [['alarm', alarmSource], ['midi', midiSource], ['hatch', hatchSource]]) {
    const app = join(dir, fixture);
    mkdirSync(app);
    writeFileSync(join(app, 'app.json'), JSON.stringify({ name: fixture, app: { id: `test.input-drain-${fixture}`, name: fixture },
      ...(fixture === 'alarm' ? { packages: [alarmInterface.name] } : {}),
      ...(fixture === 'hatch' ? { hatches: ['clock'] } : {}) }));
    writeFileSync(join(app, 'app.contract'), program);
  }
  const pkg = join(dir, 'alarm', 'node_modules', '@fixture', 'alarm');
  mkdirSync(join(pkg, 'web'), { recursive: true });
  writeFileSync(join(pkg, 'package.json'), JSON.stringify({ name: alarmInterface.name, version: alarmInterface.version,
    exports: { '.': './exact.json', './web': './web/exact.json' } }));
  writeFileSync(join(pkg, 'exact.json'), JSON.stringify(alarmInterface));
  writeFileSync(join(pkg, 'web/exact.json'), JSON.stringify({ kind: 'implementation', implements: '@fixture/alarm@^1.0',
    platform: 'web', targets: ['web'], sources: { javascript: ['index.js'] } }));
  writeFileSync(join(pkg, 'web/index.js'), alarmImplementation);
  for (const mode of modes) {
    await publish(dir, 'core', mode);
    await publish(join(dir, 'alarm'), 'alarm', mode);
    await publish(join(dir, 'midi'), 'midi', mode);
    await publish(join(dir, 'hatch'), 'hatch', mode);
  }
  browser = await suiteBrowser();
}, 120_000);

afterAll(async () => {
  await browser?.close();
  for (const server of servers.values()) server.stop(true);
  if (dir) rmSync(dir, { recursive: true, force: true });
});

async function open(mode, check, fixture = 'core') {
  const page = await browser.newPage();
  try {
    await page.goto(servers.get(`${fixture}/${mode}`).url.href);
    if (fixture === 'core') await page.waitForFunction(() => document.querySelector('[data-testid="loaded"]')?.textContent === 'true');
    else await page.waitForFunction(() => exact.ready === true || exact.ready instanceof Promise);
    return await check(page);
  } finally {
    await page.close();
  }
}

for (const mode of modes) {
  test(`${mode}: a press sees a due list entry without a timer or continuation`, async () => {
    await open(mode, async page => {
      await page.getByTestId('schedule').click();
      await page.waitForFunction(() => exact.extensions.declared().alarms[0]?.delivered === false,
        undefined, { timeout: 1500 }).catch(async error => {
        throw new Error(`${error.message}\n${await page.evaluate(() => exact.journal.join('\n'))}`);
      });
      const actual = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const before = exact.extensions.declared().alarms[0]?.delivered;
        const until = performance.now() + 25;
        while (performance.now() < until) { /* the next input owns the deadline */ }
        by('inspect').click();
        return [before, by('presses').textContent, exact.extensions.declared().alarms[0]?.delivered,
          exact.clock.timers.length];
      });
      expect(actual).toEqual([false, '1', true, 0]);
      await page.waitForFunction(() => document.querySelector('[data-testid="fired"]').textContent === '1');
    }, 'alarm');
  });

  test(`${mode}: a press expires a wake when there is no due timer`, async () => {
    await open(mode, async page => {
      await page.waitForFunction(() => !!globalThis.alarmFixture);
      await page.evaluate(() => { void alarmFixture.wake(); });
      await page.waitForFunction(() => alarmFixture.waiting);
      const actual = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const read = () => exact.extensions.wake()?.outcome;
        const before = read(), until = performance.now() + 1010;
        while (performance.now() < until) { /* leave the wake deadline's callback queued */ }
        try {
          by('inspect').click();
          return [before, read(), by('presses').textContent, by('heard').textContent, exact.clock.timers.length];
        } finally {
          alarmFixture.release();
        }
      });
      expect(actual).toEqual([null, 'expired', '1', 'clock', 0]);
    }, 'alarm');
  });

  test(`${mode}: a hatch-only clock can retire an input's target`, async () => {
    await open(mode, async page => {
      await page.waitForFunction(() => !!globalThis.exact?.hatches);
      const actual = await page.evaluate(() => {
        const original = document.querySelector('[data-testid="original"]');
        exact.hatches.after(0, () => original.remove());
        original.click();
        return [original.isConnected, document.querySelector('[data-testid="hits"]').textContent];
      });
      expect(actual).toEqual([false, '0']);
    }, 'hatch');
  });

  test(`${mode}: an arrival budgets each hatch callback and leaves the next callback due`, async () => {
    await open(mode, async page => {
      await page.waitForFunction(() => !!globalThis.exact?.hatches);
      const actual = await page.evaluate(budget => {
        let ran = 0;
        const original = document.querySelector('[data-testid="original"]');
        for (let i = 0; i <= budget; i++) exact.hatches.after(0, () => ran++);
        original.click();
        const first = ran;
        original.click();
        return [first, ran];
      }, arrivalBudget);
      expect(actual).toEqual([arrivalBudget, arrivalBudget + 1]);
    }, 'hatch');
  });

  if (mode === 'development') test(`${mode}: a hatch limit refuses once and keeps the remaining callbacks`, async () => {
    await open(mode, async page => {
      await page.waitForFunction(() => !!globalThis.exact?.hatches);
      const actual = await page.evaluate(() => {
        exact.clock.agent = true;
        const runs = [];
        for (let i = 0; i < 4096; i++) exact.hatches.after(0, () => runs.push(i));
        exact.advance(exact.clock.now, false);
        const initial = runs.length;
        for (const i of [4096, 4097, 4098]) exact.hatches.after(0, () => runs.push(i));
        document.querySelector('[data-testid="old"]').click();
        const refused = exact.journal.filter(line => line.includes('HatchFireLimit')).length;
        exact.hatchActs.command();
        exact.advance(exact.clock.now, false);
        return [initial, refused, runs.slice(4096), document.querySelector('[data-testid="hits"]').textContent];
      });
      expect(actual).toEqual([4096, 1, [4096, 4097, 4098], '1']);
    });
  });

  test(`${mode}: a MIDI answer can retire the input's target in a MIDI-only plan`, async () => {
    await open(mode, async page => {
      const actual = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const original = by('original');
        by('send').click();
        const until = performance.now() + 25;
        while (performance.now() < until) { /* keep the wake behind the click */ }
        original.click();
        return [by('messages').textContent, original.isConnected, by('hits').textContent];
      });
      expect(actual).toEqual(['1', false, '0']);
    }, 'midi');
  });

  test.each(['input', 'change', 'keydown'])(`${mode}: %s cannot reach a field retired by a due change`, async kind => {
    await open(mode, async page => {
      const actual = await page.evaluate(kind => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const field = by('field');
        by('arm-remove').click();
        field.value = 'x';
        const event = kind === 'input' ? new InputEvent(kind, { data: 'x', bubbles: true })
          : kind === 'keydown' ? new KeyboardEvent(kind, { key: 'x', bubbles: true })
          : new Event(kind, { bubbles: true });
        field.dispatchEvent(event);
        return [field.isConnected, by('typed').textContent];
      }, kind);
      expect(actual).toEqual([false, '']);
    });
  });

  test(`${mode}: the promoted editor keeps its original input binding`, async () => {
    await open(mode, async page => {
      const editor = page.locator('[data-testid="markdown"][contenteditable="true"]');
      await editor.focus();
      await page.keyboard.press('x');
      expect(await page.getByTestId('typed').textContent()).toBe('x');
    });
  });

  test(`${mode}: the browser's focusout can follow a blur that retired its target`, async () => {
    await open(mode, async page => {
      await page.getByTestId('retiring').focus();
      const result = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const original = by('retiring');
        by('selection').focus();
        const count = by('focusouts').textContent;
        original.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
        return [original.isConnected, count, by('focusouts').textContent, by('authored').textContent];
      });
      expect(result).toEqual([false, '1', '1', 'globalThis.__exactInputDrain']);
    });
  });

  test(`${mode}: reentrant focus has its own cutoff and dispatches after the press`, async () => {
    await open(mode, async page => {
      const actual = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const now = performance.now(), sample = performance.now;
        let offset = 0;
        performance.now = () => now + offset;
        const field = by('field'), nativeFocus = field.focus;
        field.focus = function (...args) { offset = 50; return nativeFocus.apply(this, args); };
        try {
          by('arm-focus').click();
          offset = 2;
          by('outer').click();
          return ['outer-late', 'nested-outer', 'nested-late'].map(id => by(id).textContent);
        } finally {
          performance.now = sample;
          field.focus = nativeFocus;
        }
      });
      expect(actual).toEqual(['false', 'true', 'true']);
    });
  });

  test(`${mode}: a focus raised by due work follows the press on the wall clock`, async () => {
    await open(mode, async page => {
      const actual = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        by('arm-focus').click();
        const until = performance.now() + 2;
        while (performance.now() < until) { /* keep the first wake behind the press */ }
        by('outer').click();
        return [document.activeElement === by('field'), by('nested-outer').textContent];
      });
      expect(actual).toEqual([true, 'true']);
    });
  });

  test.each([false, true])(`${mode}: shared publication retires the original target (skip animation: %s)`, async skip => {
    await open(mode, async page => {
      await page.waitForFunction(() => !!globalThis.exact?.presenceLive);
      const pending = await page.evaluate(skip => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const flight = by('flight');
        by('arm-shared').click();
        const start = document.startViewTransition;
        if (skip) document.startViewTransition = function (...args) {
          const transition = start.apply(this, args);
          transition.skipTransition();
          return transition;
        };
        try {
          flight.click();
          by('finish').click();
          return [flight.isConnected, typeof exact.viewTransition, by('hits').textContent];
        } finally {
          document.startViewTransition = start;
        }
      }, skip);
      expect(pending).toEqual([true, 'function', '0']);
      await page.getByTestId('landed').waitFor();
      await page.evaluate(() => exact.viewTransition());
      expect(await page.getByTestId('hits').textContent()).toBe('1');
    });
  });

  test(`${mode}: a field selection sees a due commit`, async () => {
    await open(mode, async page => {
      const actual = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        by('arm-ready').click();
        const until = performance.now() + 4;
        while (performance.now() < until) { /* leave the browser wake queued */ }
        by('selection').dispatchEvent(new Event('select', { bubbles: true }));
        return by('copied').textContent;
      });
      expect(actual).toBe('true');
    });
  });

  test(`${mode}: a running clock drains the change task's synchronous replies`, async () => {
    await open(mode, async page => {
      const actual = await page.evaluate(() => {
        const by = id => document.querySelector(`[data-testid="${id}"]`);
        const sample = performance.now.bind(performance);
        let last = sample();
        performance.now = () => {
          let now;
          do { now = sample(); } while (now <= last);
          return last = now;
        };
        try {
          by('cycle-2').click();
          by('finish').click();
          return ['replies', 'restarts', 'hits'].map(id => by(id).textContent);
        } finally {
          delete performance.now;
        }
      });
      expect(actual).toEqual(['2', '1', '1']);
    });
  });

  test(`${mode}: a press sees due work after a refused firing`, async () => {
    await open(mode, async page => {
      const result = await page.evaluate(() => {
        const by = id => document.querySelector('[data-testid="' + id + '"]');
        by('arm-ready').click();
        const until = performance.now() + 4;
        while (performance.now() < until) { /* keep the timer wake behind this click */ }
        by('copy').click();
        const refused = exact.journal.some(line => /refused saved then/.test(line));
        return [...['ready', 'copied', 'refused'].map(id => by(id).textContent), refused];
      });
      expect(result).toEqual(['true', 'true', '0', true]);
    });
  });

  for (const change of ['remove', 'leave', 'rename']) {
    test(`${mode}: a press retains its original target across ${change}`, async () => {
      await open(mode, async page => {
        if (change === 'leave') await page.waitForFunction(() => !!globalThis.exact?.presenceLive);
        const result = await page.evaluate(change => {
          const by = id => document.querySelector('[data-testid="' + id + '"]');
          const original = by('old');
          by('arm-' + change).click();
          // Dispatch in the same browser task, before the scheduled wake runs.
          original.click();
          return {
            connected: original.isConnected,
            replacement: [...document.querySelectorAll('[data-testid="old"]')].some(node => node !== original),
            renamed: original === by('renamed'),
            hits: Number(by('hits').textContent),
          };
        }, change);
        expect(result).toEqual({
          connected: change !== 'remove', replacement: change !== 'rename',
          renamed: change === 'rename', hits: change === 'rename' ? 1 : 0,
        });
      });
    });
  }

  for (const n of [2, 16, arrivalBudget - 1, arrivalBudget + 1, -1]) {
    test(`${mode}: one press drains a reply cycle of ${n} steps within its firing budget`, async () => {
      await open(mode, async page => {
        await page.clock.install({ time: 0 });
        await page.clock.pauseAt(1000);
        const start = performance.now();
        const values = await page.evaluate(n => {
          const by = id => document.querySelector('[data-testid="' + id + '"]');
          by('cycle-' + n).click();
          const before = exact.clock.epoch;
          by('finish').click();
          return [...['replies', 'restarts', 'hits'].map(id => Number(by(id).textContent)),
            exact.journal.filter(line => line.includes('TIMER_FIRE_LIMIT')).length, exact.clock.epoch - before];
        }, n);
        const exhausts = n < 0 || n >= arrivalBudget;
        const fires = values[0] + values[1];
        expect(fires).toBe(exhausts ? arrivalBudget : n + 1);
        expect(values.slice(1)).toEqual([1, 1, Number(exhausts), fires + 1]);
        console.info('INPUT_DRAIN_FIRES', mode, n, fires, (performance.now() - start).toFixed(2));
      });
    }, 30_000);
  }
}
