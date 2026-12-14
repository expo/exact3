import { demangle } from '../build-ledger.mjs';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { describe, test } from 'bun:test';
import { inspectWasm } from '../../../gpu/ring/tests/wasm-bytes.mjs';
import { NIGHTLY, games, wireMode } from '../build.mjs';
import { encode } from '../wire.mjs';
import { cargoArtifact, compilerCache } from '../../scripts/artifact.mjs';
import { assertDeviceExports, assertNoDeviceRules, assertOneCallDriver, DEVICE_EXPORTS } from './devices.mjs';
import { devicePage } from './device-harness.mjs';

const wasmNames = wasm => demangle(inspectWasm(wasm).functions.map(f => f.name));

async function buildGreybox() {
  const game = games.greybox;
  const args = ['--manifest-path', 'game/Cargo.toml', '-p', game.package];
  const child = Bun.spawn(['cargo', 'run', '--quiet', ...args, '--example', 'schema'], { stdout: 'pipe', stderr: 'inherit' });
  const schema = await new Response(child.stdout).text();
  assert.equal(await child.exited, 0);
  const { gamepadShape, argumentsShape, seed, input } = new Function(schema.replaceAll('export ', '') + '\nreturn {gamepadShape, argumentsShape, seed, input};')();
  const reader = wireMode(await readFile('game/web/wire.mjs', 'utf8'), true);
  const decode = new Function(reader.replaceAll('export ', '') + '\nreturn decode;')();
  const file = await cargoArtifact(['build', ...args, '--lib', '--release', '--target', 'wasm32-unknown-unknown'],
    { name: game.package.replaceAll('-', '_'), kind: 'cdylib', extension: 'wasm' });
  const module = await WebAssembly.compile(await readFile(file));
  assertDeviceExports(game, WebAssembly.Module.exports(module).map(e => e.name));
  const start = [...encode(game.start({}), argumentsShape), ...encode(seed, 'U64')];
  return {module, start, gamepadShape, decode, input};
}

let builtGreybox;
async function greyboxSession(check) {
  const {module, start, gamepadShape, decode, input} = await (builtGreybox ??= buildGreybox());
  const {exports: wasm} = await WebAssembly.instantiate(module);
  const session = wasm.session_new(1, 1n);
  const put = bytes => {
    const at = wasm.allocate(session, bytes.length);
    new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
  };
  try {
    put(start);
    assert.equal(wasm.make(session), 0);
    assert.equal(wasm.attach(session, 0, 640, 360, 1), 0);
    assert.equal(wasm.devices_install(session), 0);
    const holding = () => {
      assert.equal(wasm.bridge_holding(session), 0);
      const held = new Uint8Array(wasm.memory.buffer, wasm.output(session), wasm.output_len(session));
      return decode(held, {seq: input}).map(e => e.kind);
    };
    await check({wasm, session, put, gamepadShape, holding});
  } finally {
    wasm.session_free(session);
  }
}

test('Grey box Wasm accepts the gamepad snapshot encoded from its page schema', () => greyboxSession(({wasm, session, put, gamepadShape, holding}) => {
  const sample = { keys: ['KeyE'], actions: ['act'], buttons: [2], pads: [[3, 1]] };
  const bytes = encode(sample, gamepadShape);
  put(bytes.slice(0, -2));
  assert.equal(wasm.devices_pad_resume(session), 1, 'a truncated pad mask must fail');
  put(bytes);
  assert.equal(wasm.devices_pad_resume(session), 0);
  assert.equal(wasm.advance(session, 1n), 0);
  const presses = holding().filter(kind => kind.name === 'Pressed');
  assert.deepEqual(presses.map(kind => kind[0]).sort(), ['act', 'jump']);
}), 600_000);

test('Grey box Wasm keeps a queued release on refusal and drops old input on replacement', () => greyboxSession(({wasm, session, put, holding}) => {
  assert.equal(wasm.save(session), 0);
  const save = new Uint8Array(wasm.memory.buffer, wasm.output(session), wasm.output_len(session)).slice();
  assert.equal(wasm.devices_pad_button(session, 3, 0, 1), 0);
  assert.equal(wasm.advance(session, 1n), 0);
  assert.deepEqual(holding(), [{name: 'Pressed', 0: 'jump'}]);

  wasm.stamp(session, 10);
  assert.equal(wasm.devices_pad_button(session, 3, 0, 0), 0);
  put([]);
  assert.equal(wasm.load(session), 1);
  assert(wasm.message_len(session) > 0);
  assert.equal(wasm.advance(session, 1n), 0);
  assert.deepEqual(holding(), []);

  wasm.stamp(session, 20);
  assert.equal(wasm.devices_pad_button(session, 3, 0, 1), 0);
  put(save);
  assert.equal(wasm.load(session), 0);
  assert.equal(wasm.message_len(session), 0);
  assert.equal(wasm.advance(session, 1n), 0);
  assert.deepEqual(holding(), []);
}), 600_000);

function loadFullBuffer({wasm, session, put, gamepadShape}) {
  for (let i = 0; i < 256; i++) {
    put(new TextEncoder().encode('z' + i));
    assert.equal(wasm.devices_action(session, 1), 0);
  }
  assert.equal(wasm.advance(session, 1n), 0);
  assert.equal(wasm.save(session), 0);
  put(new Uint8Array(wasm.memory.buffer, wasm.output(session), wasm.output_len(session)).slice());
  assert.equal(wasm.load(session), 0);
  put(encode({keys: [], actions: [], buttons: [], pads: [[3, 0]]}, gamepadShape));
  assert.equal(wasm.devices_pad_resume(session), 0);
  assert.equal(wasm.live(session, 0), 0);
}

test('Grey box Wasm accepts a queued release after a live controller press exceeds the saved limit', () => greyboxSession(game => {
  loadFullBuffer(game);
  const {wasm, session, holding} = game;
  for (const down of [1, 0]) {
    wasm.stamp(session, 10 - down);
    assert.equal(wasm.devices_pad_button(session, 3, 1, down), 0);
  }
  assert.equal(wasm.live(session, 17), 1);
  const bytes = new Uint8Array(wasm.memory.buffer, wasm.message(session), wasm.message_len(session));
  assert.equal(new TextDecoder().decode(bytes.subarray(1, 6)), 'E0160');
  assert.equal(wasm.panicked(session), 0);
  assert.equal(wasm.live(session, 34), 0);
  assert.equal(wasm.next_tick(session), 2n);
  assert.deepEqual(holding(), []);
}), 600_000);

test('Grey box Wasm accepts suspension after consuming each rejected press and the queued focus loss', () => greyboxSession(game => {
  loadFullBuffer(game);
  const {wasm, session, holding} = game;
  for (const button of [0, 1]) {
    wasm.stamp(session, 9 + button);
    assert.equal(wasm.devices_pad_button(session, 3, button, 1), 0);
  }
  wasm.stamp(session, 11);
  assert.equal(wasm.devices_focus(session, 0), 0);
  assert.equal(wasm.clock(session, 3), 1);
  assert.equal(wasm.clock(session, 3), 1);
  assert.equal(wasm.clock(session, 3), 0);
  assert.equal(wasm.live(session, 5000), 0);
  assert.equal(wasm.next_tick(session), 1n, 'elapsed time while stopped does not advance the world');
  assert.equal(wasm.live(session, 5017), 0);
  assert.deepEqual(holding(), []);
}), 600_000);

test('Grey box Wasm accepts E when a refused East is still physically down', () => greyboxSession(game => {
  loadFullBuffer(game);
  const {wasm, session, put, holding} = game;
  wasm.stamp(session, 9);
  assert.equal(wasm.devices_pad_button(session, 3, 1, 1), 0);
  assert.equal(wasm.live(session, 17), 1);
  assert.equal(wasm.advance(session, 62n), 0);
  assert.deepEqual(holding(), []);
  put(new TextEncoder().encode('KeyE'));
  assert.equal(wasm.devices_key(session, 1), 0);
  assert.equal(wasm.advance(session, 1n), 0);
  assert.deepEqual(holding(), [{name: 'Pressed', 0: 'act'}]);
}), 600_000);

test('Grey box Wasm accepts a live stick release sampled by a delayed keyup in order', () => greyboxSession(async ({wasm, session, holding}) => {
  let time = 0, frame;
  const pad = {index: 0, connected: true, mapping: 'standard', buttons: [], axes: [0, 0]};
  const page = await devicePage({gamepad: true, held: false, browser: {
    performance: {now: () => time, timeOrigin: performance.timeOrigin},
    navigator: {getGamepads: () => [pad]},
    requestAnimationFrame(fn) { frame = fn; },
  }});
  try {
    assert.equal(wasm.live(session, 0), 0);
    assert.equal(wasm.devices_pad_join(session, 0), 0);
    page.canvas.dispatch('keydown', {code: 'KeyQ', timeStamp: 10});
    time = 20;
    pad.axes[1] = -1;
    frame();
    time = 25;
    pad.axes[1] = 0;
    page.canvas.dispatch('keyup', {code: 'KeyQ', timeStamp: 15});
    const axes = page.sent.filter(m => m.event?.name === 'PadAxis');
    assert.deepEqual(axes.map(m => m.event[2]), [-1, 0]);
    for (const {at, event} of axes) {
      wasm.stamp(session, at);
      assert.equal(wasm.devices_pad_axis(session, event[0], event[1], event[2]), 0);
    }
    assert.equal(wasm.live(session, 34), 0);
    assert.equal(wasm.next_tick(session), 2n);
    const move = holding().find(kind => kind.name === 'Axis' && kind[0] === 'move');
    assert.deepEqual(move?.[1] ?? [0, 0], [0, 0]);
  } finally {
    await page.game.close();
  }
}), 600_000);

// Each game's page under the pinned nightly and under stable, by name, where its
// delivery build leaves its named wasm.
// A page that plays by its game's own bindings (`devices`) is apart: it links them.
const required = (nightly, devices = false) => [[nightly, `game/target/web-${nightly}`], ['stable', 'game/web/target']].flatMap(([toolchain, target]) =>
  Object.values(games).filter(game => !!game.devices === devices).map(game => [`${game.name} (${toolchain})`, `${compilerCache(target, game.entry ? 'example' : 'cdylib')}/${game.entry ?? game.package.replaceAll('-', '_')}.wasm`, game]));

// Each page's wasm; refuses when any required page has none.
async function built(pages) {
  const found = [], missing = [];
  for (const [page, path, game] of pages) {
    const wasm = await readFile(path).catch(() => null);
    if (wasm) found.push([page, wasm, game]); else missing.push(`${page} at ${path}`);
  }
  assert.deepEqual(missing, [], `no page build for ${missing.join(', ')}; fix: run bun game/web/build.mjs --check --game <game>, on the pinned nightly and with --toolchain stable`);
  return found;
}

describe('a page links none of the device rules', () => {
  test('a wasm that links the input crate or the session\'s device rules is refused', () => {
    // The last is a library function named for a closure of the rules: not theirs, and a
    // name the compiler may keep for a body it shares with one a page does link.
    assertNoDeviceRules('drift', ['<exact_game_session::Session>::load', '<exact_game_session::Session>::replaced', 'exact_game_core::input::Input::held', '<core::array::drain::Drain<exact_game_session::Seed, <core::ops::try_trait::NeverShortCircuit<bool>>::wrap_mut_1<exact_game_session::Seed, <exact_game_session::devices::Devices>::reconcile::{closure#4}>::{closure#0}> as core::ops::drop::Drop>::drop']);
    for (const method of ['host_pad', 'resume_physical', 'resume_controls', 'admit_controls', 'virtual_motion']) {
      const symbol = `<exact_game_session::Session<()>>::${method}`;
      assert.throws(() => assertNoDeviceRules('drift', [symbol]), /links the device rules/);
    }
    for (const name of ['<exact_game_input::hub::Hub>::raw_into', 'core::ptr::drop_glue::<exact_game_input::hub::Hub>', '<exact_game_session::devices::Devices as exact_game_session::devices::Rules>::replaced', 'exact_game_session::devices::units', '<exact_game_session::Session>::held', '<exact_game_session::Session>::device', '<exact_game_session::Session<()>>::device', '<exact_game_session::Session<()>>::device_epoch', '<exact_game_session::Session<()>>::wants_pointer', '<exact_game_session::Session<()>>::device_bindings', '<exact_game_session::Session<()>>::wheel_scaled']) {
      assert.throws(() => assertNoDeviceRules('drift', [name]), /drift takes no device events and its wasm links the device rules \(1 functions\)/);
    }
  });

  test('each game\'s page under the pinned nightly and under stable links none of them', async () => {
    const pages = await built(required(NIGHTLY));
    assert.equal(pages.length, 2 * Object.values(games).filter(game => !game.devices).length);
    for (const [page, wasm] of pages) assertNoDeviceRules(page, wasmNames(wasm));
  });

  test('a page that plays by its bindings links them and exports each of the rules\' calls; the others export none', async () => {
    const pages = await built(required(NIGHTLY, true));
    assert(pages.length >= 2, 'a page plays by its bindings');
    for (const [page, wasm, game] of pages) {
      const exports = WebAssembly.Module.exports(new WebAssembly.Module(wasm)).map(e => e.name);
      assert.throws(() => assertNoDeviceRules(page, wasmNames(wasm)), /links the device rules/);
      assertDeviceExports(game, exports);
      // The seeds: the exports without the declaration, and the declaration with each export missing in turn.
      assert.throws(() => assertDeviceExports({ name: page }, exports), /does not say it plays by its bindings/);
      for (const missing of DEVICE_EXPORTS) assert.throws(() => assertDeviceExports({ name: page, devices: true }, exports.filter(name => name !== missing)), /plays by its bindings and its wasm exports .* of devices_install, .*; fix: add exact_game_web::export_devices!/, missing);
    }
    for (const [page, wasm] of await built(required(NIGHTLY))) {
      const exports = WebAssembly.Module.exports(new WebAssembly.Module(wasm)).map(e => e.name);
      assertDeviceExports({ name: page }, exports);
      // The seed: a page that says it plays by its bindings and exports none of the rules.
      assert.throws(() => assertDeviceExports({ name: page, devices: true }, exports), /plays by its bindings and its wasm exports none of/);
    }
  });

  // The seed: the pinned nightly's drift page missing, as when only another
  // nightly's pages were built.
  test('seeded: a required page with no build is refused by name', async () => {
    const pages = required(NIGHTLY).map(([page, path]) => [page, page.startsWith('drift (nightly') ? path.replace(NIGHTLY, 'nightly-2000-01-01') : path]);
    await assert.rejects(built(pages), new RegExp(`no page build for drift \\(${NIGHTLY}\\) at game/target/web-nightly-2000-01-01/`));
  });

  // The seed: a session that installs the device rules for every world, which links
  // them into the fixture's page. No other step builds it, so the test does.
  test('seeded: a page whose session installs the device rules is refused', async () => {
    const target = 'game/target/web-seed-devices';
    const env = { ...process.env, CARGO_TARGET_DIR: target, CARGO_ENCODED_RUSTFLAGS: '--cfg=web_seed_devices' };
    const path = await cargoArtifact(['build', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-web-fixture', '--release', '--target', 'wasm32-unknown-unknown'],
      { name: 'exact_game_web_fixture', kind: 'cdylib', extension: 'wasm' }, { env });
    const names = wasmNames(await readFile(path));
    assert.throws(() => assertNoDeviceRules('drift', names), /drift takes no device events and its wasm links the device rules/);
  }, 600_000);
});


test('Starter refuses a view index even with one single-view driver', () => {
  const singleView = games['starter-2d'].check?.singleView;
  assert.equal(singleView, true);
  const driver = '<exact_game_session::Session<()>>::call_driver';
  assertOneCallDriver([driver], true);
  for (const index of ['exact_game_session::views::ViewIndex::get', '<exact_game_session::views::ViewIndex>::get', '<exact_game_session::views::ViewIndex as exact_game_session::views::ViewSlots>::get']) {
    assert.throws(() => assertOneCallDriver([driver, index], singleView), /single-view delivery links ViewIndex/);
  }
});

test('Starter refuses concrete ViewIndex drop glue', () => {
  const driver = '<exact_game_session::Session<()>>::call_driver';
  assertOneCallDriver([driver], true);
  for (const name of ['core::ptr::drop_in_place::<exact_game_session::views::ViewIndex>', 'core::ptr::drop_glue::<exact_game_session::views::ViewIndex>',
    'core::ptr::drop_in_place::<alloc::boxed::Box<exact_game_session::views::ViewIndex>>',
    'core::ptr::drop_in_place::<core::option::Option<alloc::boxed::Box<exact_game_session::views::ViewIndex>>>']) {
    assert.throws(() => assertOneCallDriver([driver, name], true), /single-view delivery links ViewIndex/, name);
  }
});

test('Starter admits names that only resemble the qualified ViewIndex', () => {
  const driver = '<exact_game_session::Session<()>>::call_driver';
  for (const name of ['exact_game_session::views::ViewIndexer::get', 'my_game::MyViewIndexer::get',
    'core::ptr::drop_in_place::<alloc::boxed::Box<my_game::views::ViewIndex>>', 'core::ptr::drop_in_place::<my_exact_game_session::views::ViewIndex>']) {
    assertOneCallDriver([driver, name], true);
  }
});

test('Starter refuses renderer variants', () => {
  const driver = '<exact_game_session::Session<()>>::call_driver';
  assertOneCallDriver([driver], true);
  for (const name of ['<exact_game_render_core::gpu::Gpu>::prepare_variant::<false>', 'exact_game_render_core::gpu::Gpu::variant']) {
    assert.throws(() => assertOneCallDriver([driver, name], true), /single-view delivery links renderer variants/, name);
  }
});

test('Starter refuses view geometry tracking', () => {
  const driver = '<exact_game_session::Session<()>>::call_driver';
  assertOneCallDriver([driver], true);
  for (const name of ['<exact_game_render_core::renderer::Renderer>::track_view_geometry',
    '<exact_game_render_core::records::WorldViews as exact_game_render_core::records::GeometryViews>::update',
    '<exact_game_render_core::records::WorldUsers>::insert',
    'core::ptr::drop_in_place::<alloc::boxed::Box<exact_game_render_core::records::WorldViews>>']) {
    assert.throws(() => assertOneCallDriver([driver, name], true), /single-view delivery links view geometry tracking/, name);
  }
  // A library body the compiler shares between instantiations may keep this name.
  for (const name of ['<exact_game_render_core::records::WorldViewsLike>::update', '<my_game::records::WorldUsers>::insert',
    '<alloc::vec::Vec<alloc::vec::Vec<exact_game_render_core::records::WorldUsers>>>::extend_trusted::<core::iter::adapters::take::Take<core::iter::sources::repeat_with::RepeatWith<<alloc::vec::Vec<exact_game_render_core::records::WorldUsers>>::new>>>']) {
    assertOneCallDriver([driver, name], true);
  }
});
