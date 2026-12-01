// The tool a game's launcher runs (LLP 1183.009 O4): `game new <dir> [--starter <kind>]
// [--member]`, and from a game's directory `test [filter]`, `prove`, `ship`, `engine --at
// <path>`, `engine <commit>` and `guide`. A refusal is one line with its fix, and exit 2.
import { assertBunVersion } from '../web/bun-pin.mjs';
import { BODIES, main } from './tool.mjs';
import { Refusal } from './line.mjs';
import { ship } from './ship.mjs';

assertBunVersion();

try { await main(process.argv.slice(2), { commands: { ...BODIES, ship } }); }
catch (error) {
  if (!(error instanceof Refusal)) throw error;
  console.error(`refused: ${error.message}`);
  process.exit(2);
}
