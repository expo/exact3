// Publish package-declared `exact.json` `web.assets` into `<out>/assets/<pkg>/<relpath>`
// (LLP 1203 D3), matching `web/src/assets.rs` path conventions and confinement rules.
// Apps with no direct dependencies declaring `web.assets` incur zero output bytes (P9).
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, realpathSync } from 'node:fs';
import { dirname, isAbsolute, resolve, sep } from 'node:path';

function findPackageJson(startDir) {
  let cur = resolve(startDir);
  while (true) {
    const candidate = resolve(cur, 'package.json');
    if (existsSync(candidate)) return candidate;
    const parent = dirname(cur);
    if (parent === cur) return null;
    cur = parent;
  }
}

function findInstalledPackage(startDir, name) {
  let cur = resolve(startDir);
  while (true) {
    const candidate = resolve(cur, 'node_modules', name);
    if (existsSync(resolve(candidate, 'package.json'))) return candidate;
    const parent = dirname(cur);
    if (parent === cur) return null;
    cur = parent;
  }
}

function validateRelPath(pkg, rel) {
  if (typeof rel !== 'string' || rel.length === 0) {
    throw new Error(`bake-web-asset-path: ${pkg} declares an empty web.assets path`);
  }
  if (isAbsolute(rel) || rel.includes('\\') || rel.includes('\0')) {
    throw new Error(`bake-web-asset-path: ${pkg} declares invalid web.assets path "${rel}"`);
  }
  const parts = rel.split('/');
  if (parts.some(p => p === '' || p === '.' || p === '..')) {
    throw new Error(`bake-web-asset-path: ${pkg} declares traversing web.assets path "${rel}"`);
  }
}

export function copyPackageWebAssets(appDir, outDir) {
  const pkgJsonPath = findPackageJson(appDir);
  if (!pkgJsonPath) return [];
  const manifest = JSON.parse(readFileSync(pkgJsonPath, 'utf8'));
  const deps = Object.keys(manifest.dependencies ?? {}).sort();
  const published = [];

  for (const name of deps) {
    const pkgDir = findInstalledPackage(appDir, name);
    if (!pkgDir) continue;
    const declPath = resolve(pkgDir, 'exact.json');
    if (!existsSync(declPath)) continue;
    const decl = JSON.parse(readFileSync(declPath, 'utf8'));
    const assets = decl?.web?.assets;
    if (assets == null) continue;
    if (!Array.isArray(assets)) {
      throw new Error(`bake-web-assets: ${name}'s exact.json web.assets must be an array of paths`);
    }
    const canonicalPkg = realpathSync(pkgDir);
    const pkgPrefix = canonicalPkg.endsWith(sep) ? canonicalPkg : canonicalPkg + sep;
    for (const rel of assets) {
      validateRelPath(name, rel);
      const src = resolve(pkgDir, rel);
      if (!existsSync(src)) {
        throw new Error(`bake-web-asset-missing: ${name} declares web.assets entry "${rel}" which does not exist`);
      }
      if (lstatSync(src).isSymbolicLink()) {
        throw new Error(`bake-web-asset-symlink: ${name} web.assets entry "${rel}" must not be a symlink`);
      }
      const canonicalSrc = realpathSync(src);
      if (!canonicalSrc.startsWith(pkgPrefix)) {
        throw new Error(`bake-web-asset-path: ${name} web.assets entry "${rel}" resolves outside package root`);
      }
      const destRel = `assets/${name}/${rel}`;
      const dest = resolve(outDir, destRel);
      mkdirSync(dirname(dest), { recursive: true });
      cpSync(canonicalSrc, dest);
      published.push(destRel);
    }
  }
  return published;
}
