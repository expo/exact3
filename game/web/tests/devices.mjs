// A page links the device rules only when it plays by its game's own bindings
// (`devices: true` in its description, the whole-game tier's part): neither the
// input crate nor the session's module of them, by a function's demangled path,
// is in another page. A host that takes device events reaches them by installing
// them (`Session::devices`); a page does through `exact_game_web::export_devices!`.
// The session's methods that read them are named here because a method's path is
// its type's, not its module's.
import assert from 'node:assert/strict';

// A rule reads the path a function is defined at, which opens its demangled name. A
// library function instantiated for a type or a closure of the rules (a drop of an
// array's iterator, say) carries their path in its arguments without being theirs, and
// the compiler may keep that name for a body it shares with one a page does link.
export const DEVICE_RULES = [
  /^<?exact_game_input::/,
  /^<?exact_game_session::devices::/,
  // A value of theirs that a page drops is theirs too.
  /^core::ptr::drop_(?:glue|in_place)::<exact_game_(?:input|session::devices)::/,
  /^<exact_game_session::Session(?:<.*>)?>::(?:devices(?:_with_wheel)?|device(?:_epoch|_bindings)?|rebind(?:_with|_seeded_refusal)?|held|host_pad|resume(?:_controls|_physical)?|binding_visits|rules(?:_ref)?|stamp|admit(?:_controls)?|pointer|wants_pointer|wheel_(?:pixels|scaled)|travel|control|ray|settings_bindings)(?:::|$)/,
];

/** Refuses a page whose wasm links any of the device rules. */
export function assertNoDeviceRules(game, names) {
  const found = names.filter(name => DEVICE_RULES.some(rule => rule.test(name)));
  assert.deepEqual(found, [], `${game} takes no device events and its wasm links the device rules (${found.length} functions); fix: reach them only through Session::devices, from a host that takes device events`);
}

export function assertOneCallDriver(names, singleView = false) {
  const drivers = names.filter(name => /^<exact_game_session::Session(?:<.*>)?>::call_driver$/.test(name));
  if (singleView) {
    assert.deepEqual(drivers, ['<exact_game_session::Session<()>>::call_driver'], 'delivery must have one single-view Session call driver');
    // The index's path anywhere in a name, as a whole token: its methods, and the
    // drop of any value that holds one (a box, an option of a box).
    const index = names.filter(name => /(?<!\w)exact_game_session::views::ViewIndex(?!\w)/.test(name));
    assert.deepEqual(index, [], 'single-view delivery links ViewIndex');
    const variants = names.filter(name => /^<?exact_game_render_core::gpu::Gpu(?:::|>::)(?:prepare_variant|variant)(?:::|$)/.test(name)
      || /^exact_game_render_core::producer::variant_index(?:::|$)/.test(name));
    assert.deepEqual(variants, [], 'single-view delivery links renderer variants');
    // The tracking of which views draw each world geometry, which a host installs
    // once a second view is attached: its types' own functions, the method that
    // installs it, and the drop of any value that holds one. A library function
    // merely instantiated for one of its types is not matched (see above).
    const tracked = '(?<!\\w)exact_game_render_core::records::World(?:Views|Users)(?!\\w)';
    const tracking = names.filter(name => new RegExp(`^<?${tracked}`).test(name)
      || new RegExp(`^core::ptr::drop_(?:glue|in_place)::<.*${tracked}`).test(name)
      || /^<exact_game_render_core::renderer::Renderer>::track_view_geometry(?!\w)/.test(name));
    assert.deepEqual(tracking, [], 'single-view delivery links view geometry tracking');
  } else assert.equal(drivers.length, 1, 'delivery must have one Session call driver');
}

/** The exports a page that plays by its bindings has, and no other page has. */
export const DEVICE_EXPORTS = ['devices_install', 'devices_key', 'devices_button', 'devices_pointer', 'devices_focus', 'devices_epoch', 'devices_action', 'devices_rebind'];
const PAD_EXPORTS = ['devices_pad_join', 'devices_pad_leave', 'devices_pad_button', 'devices_pad_axis', 'devices_pad_resume'];

/** Refuses a page that says it plays by its bindings and exports no device rules, and one that exports them and does not say so. */
export function assertDeviceExports(game, exports) {
  const found = DEVICE_EXPORTS.filter(name => exports.includes(name));
  if (game.devices) assert.deepEqual(found, DEVICE_EXPORTS, `${game.name} plays by its bindings and its wasm exports ${found.length ? found.join(', ') : 'none'} of ${DEVICE_EXPORTS.join(', ')}; fix: add exact_game_web::export_devices!(<the game's bindings>) beside exact_game_web::export!`);
  else assert.deepEqual(found, [], `${game.name} exports ${found.join(', ')} and its description does not say it plays by its bindings; fix: write devices: true in its page.mjs, or remove exact_game_web::export_devices!`);
  const pads = PAD_EXPORTS.filter(name => exports.includes(name));
  assert.deepEqual(pads, game.gamepad ? PAD_EXPORTS : [], `${game.name} must pair gamepad: true with exact_game_web::export_gamepad!()`);
}
