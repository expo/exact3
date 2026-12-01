import { assertBunVersion } from '../../../web/bun-pin.mjs';
assertBunVersion();
// Run from the repository root with the wasm32 target installed.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { homedir, tmpdir } from 'node:os';
import { cargoArtifact } from '../../../scripts/artifact.mjs';
import { brotliCompressSync } from 'node:zlib';
import { assertNoOrderedMap, demangle, ledger, stripNames } from '../../../web/build-ledger.mjs';
import { inspectWasm } from '../../../../gpu/ring/tests/wasm-bytes.mjs';

// The example's workspace-dependent crate identity affects function order and
// compressed bytes. Give the linked fixtures one identity in every checkout.
const scratch = mkdtempSync(resolve(tmpdir(), 'sweep-bytes-'));
process.on('exit', () => rmSync(scratch, { recursive: true, force: true }));
const compilerWrapper = resolve(scratch, 'compiler');
writeFileSync(compilerWrapper, `#!/bin/sh
compiler=$1
shift
case "$CARGO_CRATE_NAME" in physics_*)
  previous=
  for arg do
    shift
    case "$previous:$arg" in -C:metadata=*) arg=metadata=physics-ledger ;; esac
    set -- "$@" "$arg"
    previous=$arg
  done ;;
esac
exec "$compiler" "$@"
`, { mode: 0o755 });

const explain = process.argv.includes('--ledger');
// Seed: each exercised module with an added exported symbol of 8 KiB that
// Brotli cannot shrink must exceed its byte bar.
const seeded = process.argv.includes('--seeded-symbol');
const sysroot = execFileSync('rustc', ['--print', 'sysroot'], { encoding: 'utf8' }).trim();
const roots = [[resolve('.'), '/src'], [resolve(process.env.CARGO_HOME ?? resolve(homedir(), '.cargo')), '/cargo'], [sysroot, '/rust/sysroot']];
const env = { ...process.env, RUSTC_WRAPPER: compilerWrapper, CARGO_ENCODED_RUSTFLAGS: roots.map(([path, to]) => `--remap-path-prefix=${path}=${to}`).join('\x1f'),
  CARGO_PROFILE_RELEASE_LTO: 'fat', CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z',
  CARGO_PROFILE_RELEASE_STRIP: 'debuginfo' };
const args = ['--manifest-path', 'game/Cargo.toml', '--release', '--target', 'wasm32-unknown-unknown'];
const dims = ['2d', '3d'].map(d => 'exact-game-physics-' + d);
const budgets = new Map([[dims[0], 130224], [dims[1], 155992]]);

// The signed removal costs include their compression interactions. The
// joint removal distinguishes common sweep code from overlapping savings.
function checkSweepCosts(design, observed) {
  const header = '| Exercised sweep bytes | 2D | 3D |';
  assert(design.includes(header), 'missing D5 sweep byte accounting');
  const table = design.split(header)[1].split('\n\n')[0];
  const rows = [...table.matchAll(/^\| ([^|]+) \| (-?\d+) \| (-?\d+) \|$/gm)];
  const [reference, ...parts] = rows;
  const measured = parts.pop();
  const growth = parts.pop();
  assert.equal(reference[1], 'Reference delta over core');
  assert.equal(parts.at(-2)[1], 'Common sweep code after combined removal');
  assert.equal(parts.at(-1)[1], 'Interactions among the named removals');
  assert.equal(growth[1], 'Total growth');
  assert.equal(measured[1], 'Measured delta over core');
  for (const [i, name] of dims.entries()) {
    const bytes = row => Number(row[i + 2]);
    assert.equal(parts.reduce((sum, row) => sum + bytes(row), 0), bytes(growth), name + ' signed costs');
    assert.equal(bytes(reference) + bytes(growth), bytes(measured), name + ' measured growth');
    assert.equal(bytes(measured), observed.get(name), name + ' actual delta over core');
  }
}
function checkSourceCosts(design, observed) {
  const header = '| Source registration | Planar Brotli B over core | Spatial Brotli B over core |';
  assert(design.includes(header), 'missing D5 source registration table');
  const table = design.split(header)[1].split('\n\n')[0];
  const rows = [...table.matchAll(/^\| (None|Tiles|Heights|Both) \| ([^|]+) \| ([^|]+) \|$/gm)];
  assert.deepEqual(rows.map(row => row[1]), ['None', 'Tiles', 'Heights', 'Both']);
  for (const [, kind, planar, spatial] of rows) {
    for (const [i, text] of [planar, spatial].entries()) {
      const module = dims[i] + (kind === 'None' ? '' : '+' + kind.toLowerCase());
      if (text === 'No planar section') {
        assert.equal(i, 0);
        assert(!observed.has(module));
      } else {
        assert.equal(Number(text.replaceAll(',', '')), observed.get(module), module + ' source registration bytes');
      }
    }
  }
}
const design = new URL('../../../../llp/1188-cow-paged-deterministic-rigid-body-physics.rfc.md', import.meta.url);
async function example(pkg, name, ...rustc) {
  const path = await cargoArtifact(['rustc', ...args, '-p', pkg, '--example', name, '--', '-Copt-level=z', ...rustc],
    { name, kind: 'example', extension: 'wasm' }, { env });
  return readFileSync(path);
}
const artifacts = [['core', await example('exact-game-core', 'physics_baseline')]];
// Supply the two libraries Cargo built to the same application source.
const libs = dims.map(pkg => ({ name: pkg.replaceAll('-', '_'), kind: 'lib', extension: 'rlib' }));
const paths = await cargoArtifact(['build', ...args, '-p', dims[0], '-p', dims[1], '--lib'], libs, { env });
const libraries = paths.flatMap((path, i) => ['--extern', libs[i].name + '=' + path]);
artifacts.push(['unused', await example('exact-game-core', 'physics_baseline', ...libraries)]);
const examples = ['physics_planar', 'physics_spatial'];
for (const [i, name] of examples.entries()) artifacts.push([dims[i], await example(dims[i], name)]);
const sourceLibs = ['exact-game-rigid-source', 'exact-game-physics-sources']
  .map(pkg => ({ pkg, name: pkg.replaceAll('-', '_'), kind: 'lib', extension: 'rlib' }));
const sourcePaths = await cargoArtifact(['build', ...args, ...sourceLibs.flatMap(({ pkg }) => ['-p', pkg]), '--lib'],
  sourceLibs, { env });
const unusedSources = sourcePaths.flatMap((p, i) => ['--extern', sourceLibs[i].name + '=' + p]);
for (const [i, name] of examples.entries()) {
  const ordinary = artifacts.find(([pkg]) => pkg === dims[i])[1];
  assert.deepEqual(stripNames(await example(dims[i], name, ...unusedSources)), stripNames(ordinary));
}
// Keep the ordinary spatial game and its inputs fixed. Without these externs
// Cargo builds it from the spatial tier alone, without either recipe crate.
const recipes = ['exact-game-physics-heightfields', 'exact-game-physics-hulls']
  .map(pkg => ({ pkg, name: pkg.replaceAll('-', '_'), kind: 'lib', extension: 'rlib' }));
const recipePaths = await cargoArtifact(['build', ...args, ...recipes.flatMap(({ pkg }) => ['-p', pkg]), '--lib'],
  recipes, { env });
const recipeLibraries = recipePaths.flatMap((path, i) => ['--extern', recipes[i].name + '=' + path]);
const spatialOnly = artifacts.find(([name]) => name === dims[1])[1];
assert.deepEqual(stripNames(spatialOnly), stripNames(await example(dims[1], 'physics_spatial', ...recipeLibraries)),
  'making unselected solid recipes available changed the spatial module');
console.log('ordinary spatial module identical with both recipe libraries withheld and supplied');
artifacts.push([dims[1] + '+heightfield',
  await example(dims[1], 'physics_spatial', '--cfg', 'physics_heightfield_fixture', ...recipeLibraries)]);
artifacts.push(['collision', await example('exact-game-physics-core', 'physics_collision_baseline')]);
for (const [i, name] of examples.entries()) {
  const source = ['--cfg', 'physics_sources_fixture'];
  artifacts.push([dims[i] + '+tiles', await example(dims[i], name, ...source, '--cfg', 'physics_tiles_only')]);
  if (i === 1) {
    artifacts.push([dims[i] + '+heights', await example(dims[i], name, ...source, '--cfg', 'physics_heights_only')]);
    artifacts.push([dims[i] + '+both', await example(dims[i], name, ...source)]);
  }
  artifacts.push([dims[i] + '+collision', await example(dims[i], name, '--cfg', 'physics_collision_fixture')]);
}
for (const [i, name] of examples.entries()) {
  artifacts.push([dims[i] + '+authoring', await example(dims[i], name, '--cfg', 'physics_surface_fixture')]);
  artifacts.push([dims[i] + '+queries', await example(dims[i], name, '--cfg', 'physics_surface_fixture', '--cfg', 'physics_query_fixture')]);
}
artifacts.push([dims[1] + '+prism', await example(dims[1], 'physics_spatial', '--cfg', 'physics_prism_fixture')]);
artifacts.push([dims[1] + '+point-hull', await example(dims[1], 'physics_spatial', '--cfg', 'physics_point_hull_fixture')]);
assert.deepEqual(stripNames(artifacts[0][1]), stripNames(artifacts[1][1]));
assert.throws(() => assertNoOrderedMap([{ name: 'alloc::collections::btree::map' }]));
// The exercised modules' Brotli bars over the core fixture (LLP 1188 D5): the
// measured bytes plus five percent.
function enforceByteBar(name, compressed, baseline) {
  const delta = compressed - baseline;
  const budget = budgets.get(name);
  if (budget !== undefined && delta > budget) {
    throw new Error(`${name} exceeds its Brotli budget: ${delta} > ${budget}`);
  }
}

if (seeded) {
  const base = brotliCompressSync(stripNames(artifacts[0][1])).length;
  for (const [i, name] of examples.entries()) {
    const seeded = await example(dims[i], name, '--cfg', 'physics_added_symbol');
    const bytes = brotliCompressSync(stripNames(seeded)).length;
    assert.throws(() => enforceByteBar(dims[i], bytes, base),
      { message: `${dims[i]} exceeds its Brotli budget: ${bytes - base} > ${budgets.get(dims[i])}` });
    console.log(`${dims[i]} with added symbol refused at ${bytes - base} B`);
  }
}

async function run(stripped, entry = 'run') {
  const { instance } = await WebAssembly.instantiate(stripped);
  const hash = instance.exports[entry](3);
  assert.equal(typeof hash, 'bigint', 'run must return an i64 state digest');
  return hash.toString();
}

// A valid module with the same entry point that traps when executed.
const trap = Uint8Array.from([
  0, 97, 115, 109, 1, 0, 0, 0,
  1, 6, 1, 96, 1, 127, 1, 126,
  3, 2, 1, 0,
  7, 7, 1, 3, 114, 117, 110, 0, 0,
  10, 5, 1, 3, 0, 0, 11,
]);
await assert.rejects(() => run(trap), WebAssembly.RuntimeError);

function checkSourceSelection(name, functions) {
  const sourceSymbols = functions.filter(f => /exact_game_(?:rigid_source|physics_sources)::|exact_game_physics_(?:2d|3d)::(?:source_geometry|contact_world)::|::geometry::(?:obstacle|source_contact|.*::source_(?:mesh|patch|material|segment))\b/.test(f.name)).length;
  const kind = name.split('+')[1];
  const tiles = kind === 'tiles' || kind === 'both', heights = kind === 'heights' || kind === 'both';
  assert.equal(sourceSymbols > 0, tiles || heights, name + ' rigid source selection');
  const tileProducer = functions.filter(f => /exact_game_rigid_source::tiles::|exact_game_tiles::(?:layer|watch)::/.test(f.name));
  const heightProducer = functions.filter(f => /exact_game_rigid_source::heights::/.test(f.name));
  assert.equal(tileProducer.length > 0, tiles, name + ' tile producer selection');
  assert.equal(heightProducer.length > 0, heights, name + ' height producer selection');
  if (tiles && !heights) {
    assert(!functions.some(f => /HeightReceipt|fixture::height::Ground|physics_sources::selection::(?:facet|fan)\b/.test(f.name)), name + ' contains height code');
  }
  if (heights && !tiles) {
    assert(!functions.some(f => /TileReceipt|exact_game_tiles::|exact_game_rigid_source::part::Tile>|physics_sources::selection::tile\b/.test(f.name)), name + ' contains tile code');
  }
  if (name === dims[0] + '+tiles') {
    assert(!functions.some(f => /physics_sources::selection::(?:facet|fan|tile)\b/.test(f.name)), 'planar spatial faces');
  }
  return sourceSymbols;
}

// Compare raw function bodies by symbol across two builds. Sum duplicate
// names before subtraction so a second instantiation contributes its bytes.
const symbols = new Map();
const checked = await Promise.allSettled(artifacts.map(async ([name, named]) => {
  const accounting = inspectWasm(named);
  // The page's own demangling: a GNU demangler asked plainly adds a hash to each crate's name.
  const names = demangle(accounting.functions.map(f => f.name));
  assert(names.some(n => n.includes('exact_game_core::')), 'expected demangled core symbols');
  assert(!names.some(n => /::flt2dec::|core::fmt::float::/.test(n)), `${name} links float formatting`);
  const { functions, rows } = ledger(named, accounting, names);
  assertNoOrderedMap(functions);
  // Every query path by its module or its function name, wherever it is linked.
  const queryPath = /exact_game_physics_(?:2d|3d)::.*(?:query_api::|query_shapes::|>?::query_(?:read|parts|core|triangles|leaves)\b)|exact_game_physics_core::query::/;
  const querySymbols = functions.filter(f => queryPath.test(f.name)).length;
  if (name.endsWith('+queries')) {
    assert(querySymbols > 0, name + ' exercises the rigid query code');
  } else {
    assert.equal(querySymbols, 0, name + ' links query code without selecting it');
  }
  // Count the optional recipe and window modules. Every spatial step includes
  // the kernel dispatch, part walk, cold subshape seek and solver path callback.
  const terrainPath = /exact_game_physics_heightfields::|exact_game_physics_3d::(?:mesh_windows|geometry::mesh_window)::/;
  const terrainSymbols = functions.filter(f => terrainPath.test(f.name)).length;
  assert.equal(terrainSymbols > 0, name.endsWith('+heightfield'), name + ' terrain code selection');
  const sourceSymbols = checkSourceSelection(name, functions);
  if (name === dims[1] + '+both') {
    for (const kind of ['tiles', 'heights']) {
      assert.throws(() => checkSourceSelection(dims[1] + '+' + kind, functions), /producer selection/);
    }
  }
  if (explain) {
    const totals = new Map();
    for (const f of functions) totals.set(f.name, (totals.get(f.name) ?? 0) + f.bytes);
    symbols.set(name, totals);
  }
  const hullRecipes = functions.filter(f => /::added_hulls::|exact_game_physics_hulls::/.test(f.name)).length;
  if (/\+(prism|point-hull)$/.test(name)) {
    // A small recipe may inline completely into the fixture.
    assert.notDeepEqual(stripNames(named), stripNames(spatialOnly), name + ' must exercise its recipe');
  } else {
    assert.equal(hullRecipes, 0, name + ' links a hull recipe without selecting it');
  }
  const stripped = stripNames(named);
  const hash = name === 'collision' ? undefined : await run(stripped);
  const collisionHash = name.includes('collision') ? await run(stripped, 'collision_query') : undefined;
  const surfaceHash = /\+(authoring|queries)$/.test(name) ? await run(stripped, 'run_surface') : undefined;
  const code = accounting.sections['10'];
  const data = accounting.sections['11'];
  const definitionBytes = Object.fromEntries(Object.entries(rows)
    .sort((a, b) => b[1] - a[1]).slice(0, 10));
  const largest = functions.sort((a, b) => b.bytes - a.bytes).slice(0, 6);
  return { name, stripped: stripped.length, brotli: brotliCompressSync(stripped).length,
    ...(explain ? {
      sections: { code, data, other: stripped.length - code - data },
      definitionBytes, largest,
    } : {}),
    orderedMapSymbols: 0, querySymbols, terrainSymbols, sourceSymbols, hullRecipes, hash, collisionHash, surfaceHash };
}));
const failures = checked.flatMap((result, i) => result.status === 'rejected'
  ? [new Error(artifacts[i][0], { cause: result.reason })] : []);
if (failures.length) throw new AggregateError(failures, 'Wasm shipment checks failed');

const baseline = checked[0].value.brotli;
const collision = checked.find(({ value }) => value.name === 'collision').value;
for (const { value } of checked) {
  const delta = value.brotli - baseline;
  const budget = budgets.get(value.name);
  const collisionDelta = value.name.endsWith('+collision') ? value.brotli - collision.brotli : undefined;
  if (collisionDelta !== undefined) {
    assert.equal(value.collisionHash, collision.collisionHash, 'the linked collider query must agree');
    const physicsName = value.name.slice(0, -'+collision'.length);
    const original = checked.find(({ value }) => value.name === physicsName).value;
    assert.equal(value.hash, original.hash, 'the collision control must preserve the exercised tick');
  }
  console.log(JSON.stringify({ ...value, delta, collisionDelta, budget,
    withinBudget: budget === undefined ? undefined : delta <= budget }));
}
for (const { value } of checked) {
  enforceByteBar(value.name, value.brotli, baseline);
}
if (explain) {
  for (const tier of dims) {
    for (const kind of ['', '+tiles', '+heights', '+both']) {
      const current = tier + kind;
      if (!symbols.has(current)) continue;
      const before = symbols.get(kind ? tier : 'core');
      const increment = [...symbols.get(current)].map(([name, bytes]) => ({ name, bytes: bytes - (before.get(name) ?? 0) }))
        .filter(f => f.bytes > 0).sort((a,b) => b.bytes - a.bytes || a.name.localeCompare(b.name)).slice(0,10);
      console.log(JSON.stringify({ module: current, largestIncrement: increment }));
    }
  }
}
const observed = new Map(checked.map(({ value }) => [value.name, value.brotli - baseline]));
const text = readFileSync(design, 'utf8');
checkSweepCosts(text, observed);
const offByOne = new Map(observed);
offByOne.set(dims[0], observed.get(dims[0]) + 1);
assert.throws(() => checkSweepCosts(text, offByOne), /actual delta over core/);

checkSourceCosts(text, observed);
const extraTileByte = new Map(observed);
extraTileByte.set(dims[0] + '+tiles', observed.get(dims[0] + '+tiles') + 1);
assert.throws(() => checkSourceCosts(text, extraTileByte), /source registration bytes/);
