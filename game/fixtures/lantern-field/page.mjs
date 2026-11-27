/** Lantern Field's page: the first whole game, the capabilities tier, its own HTML, and a check page of capability probes. */
export default {
  name: 'lantern-field',
  package: 'exact-game-lantern-field',
  title: 'Lantern Field',
  tier: 'capabilities',
  html: 'web/index.html',
  record: { nightly: 'lantern-field', stable: 'lantern-field-stable' },
  shaders: 'WGSL strings, shapes, numbers and palette in fixture.wasm; the atlas is generated at startup',
  start: options => ({ paused: false, moths: options.moths ?? 240, field_scale: options.fieldScale ?? 1, seeded: { name: 'None' } }),
  keys: { ArrowRight: 'right', KeyD: 'right', ArrowLeft: 'left', KeyA: 'left', ArrowUp: 'up', KeyW: 'up', ArrowDown: 'down', KeyS: 'down', Space: 'ring' },
  // The page imports `driveTenSeconds` from its check module; the delivery host re-exports it.
  check: { example: 'capability_refusals', wasm: 'probes.wasm', module: 'web/browser-check.mjs', exports: ['driveTenSeconds'], seeds: ['post-picture'] },
  refusals: { file: 'src/refusal.rs', count: 2, marker: 'use 1 for the normal field' },
  namesHeld: {
    nightly: ['Args', 'Emit', 'Entity', 'Number', 'Pose', 'Quat', 'Shape', 'Sprite', 'Text', 'Vec2', 'Vec3', 'Vignette', 'WorldPose'],
    stable: ['Args', 'Emit', 'Entity', 'InHierarchy', 'Keeper', 'Lantern', 'Moth', 'None', 'Number', 'Pose', 'Quat', 'Round', 'Shape', 'Sprite', 'Text', 'Transform', 'Vec2', 'Vec3', 'Vignette', 'WorldMatrix', 'WorldPose'],
  },
  // On stable the spatial index's sorts and float formatting are still linked; each only falls.
  allowances: { stable: { sort: 21_884, float: 20_694 } },
};
