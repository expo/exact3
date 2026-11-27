// Builds Plant Life's page from nothing: writes the art into `assets/art`
// (`art/art.mjs`), holds what it wrote to the corpus's pin (`art/pin.mjs`), then
// runs the common page build with the arguments given. From the repository root:
// `bun game/fixtures/plant-life/build.mjs [--development | --toolchain stable] [--check] [--serve]`.
import { join } from 'node:path';
import { make } from './art/pin.mjs';

make(join(import.meta.dir, 'assets/art'));
const root = join(import.meta.dir, '../../..');
const args = ['bun', 'game/web/build.mjs', '--game', 'plant-life', ...process.argv.slice(2)];
const build = Bun.spawnSync(args, { cwd: root, stdio: ['inherit', 'inherit', 'inherit'] });
process.exit(build.exitCode ?? 1);
