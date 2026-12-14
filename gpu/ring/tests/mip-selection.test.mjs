import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { bundleJs, frameMipCommands } from '../../../game/web/build.mjs';

async function bundled(mips, compute = false) {
  const sources = {};
  for (const file of ['ring.mjs', 'command-reader.mjs', 'reply-schema.mjs']) {
    sources[`./${file}`] = (await readFile(`gpu/ring/${file}`, 'utf8'))
      .replaceAll('EXACT_GPU_MIPS', String(mips))
      .replaceAll('EXACT_GPU_COMPUTE', String(compute));
  }
  const { main } = await bundleJs('./ring.mjs', sources);
  return main.code;
}
function noMips(code) {
  for (const text of ['CreateMipTexture', 'WriteTextureMip', 'texture mip count', 'texture mip bounds', 'mipLevelCount', 'mipLevel:']) {
    assert(!code.includes(text), `unused mip command remains: ${text}`);
  }
}
test('a frame without mip commands links no mip reader or checks', async () => {
  noMips(await bundled(false));
});
test('the linked mip reader seed is refused by the same byte check', async () => {
  const code = await bundled(true);
  assert(code.includes('CreateMipTexture') && code.includes('WriteTextureMip'));
  assert.throws(() => noMips(code), /unused mip command remains/);
});

test('the compiler links select the mip readers', () => {
  assert(frameMipCommands(['<exact_game_render_core::producer::Registrar>::mip_texture']));
  assert(!frameMipCommands(['<exact_game_render_core::producer::Registrar>::texture']));
  assert(frameMipCommands(['<exact_game_render_core::producer::Registrar>::mip_array']));
  assert(frameMipCommands(['<exact_game_render_core::renderer::Renderer>::write_layer_mip']));
  assert(!frameMipCommands(['<exact_game_render_core::producer::Registrar>::array']));
});
