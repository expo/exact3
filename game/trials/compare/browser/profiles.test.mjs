import { expect, test } from 'bun:test';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { measureProfiles } from './profiles.mjs';

test('a refused build keeps its exit and missing byte measurement in the profile', async () => {
  const output = await mkdtemp(join(tmpdir(), 'compare-profiles-'));
  try {
    await measureProfiles(output, [''], async (args, env) => {
      if (env.GAME_WEB_DIST) {
        const refused = args.includes('nightly-2026-08-21');
        const bytes = refused ? { directory: 'fixture' } : { total: { brotli: 42 }, ceiling: 64 };
        await writeFile(join(env.GAME_WEB_DIST, 'bytes.json'), JSON.stringify(bytes));
        return { log: '', exit: refused ? 1 : 0 };
      }
      await writeFile(args[args.indexOf('--output') + 1], '{"table":[]}');
      return { log: '', exit: 0 };
    });
    const [profile] = JSON.parse(await readFile(join(output, 'profiles.json'), 'utf8'));
    expect(profile.pages).toHaveLength(8);
    expect(profile.pages[0]).toEqual({ game: 'drift', toolchain: 'nightly-2026-08-21', exit: 1, brotli: null, ceiling: null });
    expect(profile.pages[1]).toEqual({ game: 'drift', toolchain: 'stable', exit: 0, brotli: 42, ceiling: 64 });
  } finally {
    await rm(output, { recursive: true, force: true });
  }
});
