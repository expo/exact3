// The pin of Plant Life's art: the SHA-256 of every file `art.mjs` writes, by
// name, in name order. The page's build (`../build.mjs`), a window's bake
// (`../scripts/art`) and the generator's check (`art.test.mjs`) hold the
// corpus to it. `bun art/pin.mjs <dir>` writes the art into `dir` and holds it.
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';

// The corpus pinned: each crop's soil mound its own model, and each stage
// below mature at its rule's fraction of the mature plant, the seedling the
// first stage's plant, smaller.
export const PINNED = '8920b583a3b247ef7134eb8b58af98b1e99fbbaa9b855ff1be555e01812932bb';

/** The files under `out`, in name order. */
export function files(out) {
  return readdirSync(out, { recursive: true }).map(String).filter(f => !f.endsWith('textures')).sort();
}

/** The SHA-256 of every file under `out`, its name and its bytes, in name order. */
export function digest(out) {
  const h = createHash('sha256');
  for (const f of files(out)) h.update(f).update('\0').update(readFileSync(join(out, f)));
  return h.digest('hex');
}

/** Writes the art into `dir` afresh. Refused: a generator that fails, and a corpus that is not the pinned one. */
export function make(dir) {
  rmSync(dir, { recursive: true, force: true });
  const run = Bun.spawnSync(['bun', join(import.meta.dir, 'art.mjs'), dir], { stdout: 'inherit', stderr: 'inherit' });
  if (run.exitCode !== 0) throw new Error(`the art's generator exited ${run.exitCode}`);
  const read = digest(dir);
  if (read !== PINNED) throw new Error(`the art written reads ${read}, and its pin is ${PINNED}; fix: if the generator's change is meant, pin what it writes in game/fixtures/plant-life/art/pin.mjs and run \`bun test game/fixtures/plant-life/art\``);
}

if (import.meta.main) make(process.argv[2]);
