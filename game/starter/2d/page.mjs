/** The page: one marker the arrow keys move, on the simple tier. */
export default {
  name: 'starter-2d',
  package: 'exact-game-starter-2d',
  title: 'Starter 2D',
  tier: 'simple',
  check: { singleView: true },
  html: 'web/index.html',
  // The seed a page's world starts from: `SEED` in src/lib.rs, which the build holds this to.
  seed: 1,
  shaders: 'shapes in fixture.wasm; the atlas is one white texel',
  start: options => ({ paused: !!options.paused, stride: options.stride ?? 4 }),
  keys: { ArrowLeft: 'left', KeyA: 'left', ArrowRight: 'right', KeyD: 'right' },
  // Names a delivery still holds until the engine's owners of them change. Each list only falls.
  namesHeld: {
    nightly: ['Args', 'Entity', 'Pose', 'Quat', 'Shape', 'Sprite', 'Vec3'],
    stable: ['Args', 'Entity', 'Pose', 'Quat', 'Shape', 'Sprite', 'Vec3', 'WorldPose'],
  },
};
