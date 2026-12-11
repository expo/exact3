/** The page: a sunlit 3D courtyard with shadows, AO, bloom and lighting presets. */
export default {
  name: 'starter-3d',
  package: 'exact-game-starter-3d',
  title: 'Starter 3D',
  tier: 'capabilities',
  html: 'web/index.html',
  // The seed a page's world starts from: `SEED` in src/lib.rs, which the build holds this to.
  seed: 1,
  shaders: 'lit 3D solids with shadows and GPU surface effects, grade, filmic tone map and vignette in fixture.wasm',
  start: options => ({ paused: !!options.paused, stride: options.stride ?? 8 }),
  keys: {
    ArrowLeft: 'left', KeyA: 'left',
    ArrowRight: 'right', KeyD: 'right',
    ArrowUp: 'forward', KeyW: 'forward',
    ArrowDown: 'back', KeyS: 'back',
    Space: 'mood',
  },
  // Names a delivery still holds until the engine's owners of them change. Each list only falls.
  namesHeld: {
    nightly: ['Args', 'Atmosphere', 'Entity', 'Environment', 'Fill', 'Grade', 'Lamp', 'Pose', 'Quat', 'Solid', 'Spot', 'ToneMap', 'Vec3', 'Vignette'],
    stable: ['Args', 'Atmosphere', 'Entity', 'Environment', 'Fill', 'Grade', 'Lamp', 'Mood', 'Pose', 'Quat', 'SkyMood', 'Solid', 'Spot', 'ToneMap', 'Vec3', 'Vignette', 'WorldPose'],
  },
  // Stable keeps what the engine's crates link and nightly's rebuilt library drops: slice sorts, and floats formatted in panic messages.
  allowances: { stable: { sort: 16_384, float: 18_787 } },
};
