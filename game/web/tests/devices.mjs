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
  /<exact_game_session::Session>::(?:devices|device|rebind|held|resume|binding_visits|rules|rules_ref|stamp|admit|pointer)$/,
];

/** Refuses a page whose wasm links any of the device rules. */
export function assertNoDeviceRules(game, names) {
  const found = names.filter(name => DEVICE_RULES.some(rule => rule.test(name)));
  assert.deepEqual(found, [], `${game} takes no device events and its wasm links the device rules (${found.length} functions); fix: reach them only through Session::devices, from a host that takes device events`);
}

/** The exports a page that plays by its bindings has, and no other page has. */
export const DEVICE_EXPORTS = ['devices_install', 'devices_key', 'devices_button', 'devices_pointer', 'devices_focus', 'devices_action', 'devices_rebind'];

/** Refuses a page that says it plays by its bindings and exports no device rules, and one that exports them and does not say so. */
export function assertDeviceExports(game, exports) {
  const found = DEVICE_EXPORTS.filter(name => exports.includes(name));
  if (game.devices) assert.deepEqual(found, DEVICE_EXPORTS, `${game.name} plays by its bindings and its wasm exports ${found.length ? found.join(', ') : 'none'} of ${DEVICE_EXPORTS.join(', ')}; fix: add exact_game_web::export_devices!(<the game's bindings>) beside exact_game_web::export!`);
  else assert.deepEqual(found, [], `${game.name} exports ${found.join(', ')} and its description does not say it plays by its bindings; fix: write devices: true in its page.mjs, or remove exact_game_web::export_devices!`);
}
