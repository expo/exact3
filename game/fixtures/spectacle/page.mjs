/** Exact3 Spectacle: six live-switchable 3D showstopper scenes in WebGPU + WASM. */
export default {
  name: 'spectacle',
  package: 'exact-game-spectacle',
  title: 'Exact3 Spectacle',
  tier: 'whole',
  html: 'web/index.html',
  shaders: 'lit 3D solids, shadows, clustered lamps, GPU particles, stylized Gerstner water, 6-way blast plumes, scorch decals, XPBD soft bodies, Radiance Cascades GI, volumetric atmosphere, shockwave distortion, a procedural beech wood with its own sun cascades and lit mist, bloom, and AgX tone mapping',
  start: options => ({ scene: options.scene ?? 0 }),
  keys: {
    Digit1: 'scene0',
    Digit2: 'scene1',
    Digit3: 'scene2',
    Digit4: 'scene3',
    Digit5: 'scene4',
    Digit6: 'scene5',
    Space: 'act',
    KeyE: 'secondary',
    KeyR: 'reset',
    KeyH: 'toggle_hud',
  },
};
