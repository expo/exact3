// A game's launcher runs this tool (LLP 1183.009 O4). A refusal prints its fix and exits 2.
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
