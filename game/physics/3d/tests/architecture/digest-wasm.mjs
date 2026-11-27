const [planar, spatial] = process.argv.slice(2);
for (const [dimension, path] of [['2d', planar], ['3d', spatial]]) {
  const { instance } = await WebAssembly.instantiate(await Bun.file(path).arrayBuffer());
  const digest = BigInt.asUintN(64, instance.exports.physics_digest());
  console.log(dimension + ' 0x' + digest.toString(16).padStart(16, '0'));
}
