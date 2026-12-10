import { statSync } from "node:fs";
import { dirname, resolve } from "node:path";

export function packageConfig(bindings, { release = false } = {}) {
  const out = new Map();
  for (const [extension, iface] of Object.entries(bindings)) {
    const declared = iface.declaration.config?.web;
    if (!declared) continue;
    const given = iface.settings ?? {}, config = {};
    for (const [key, d] of Object.entries(declared)) {
      let value = given[key];
      if (d.type === 'env' && value !== undefined) value = typeof value?.env === 'string' ? process.env[value.env] : undefined;
      const required = d.required === true || (d.required === 'release' && release);
      if ((value === undefined || value === '') && required) {
        const how = d.type === 'env' ? `{"env": "<VARIABLE>"} naming a variable that is set` : `a ${d.type}`;
        throw new Error(`${d.missing ?? 'bake-config-missing'}: app.json "packages": {"${iface.name}": {"web": {"${key}": …}}} needs ${how}`);
      }
      if (value !== undefined && value !== '') config[key] = value;
    }
    out.set(extension, config);
  }
  return out;
}

/** Each compiler-selected extension's web implementation. The compiler's
 * admission selected each provider and checked its version range. */
export function webImplementations(bindings) {
  const out = new Map();
  for (const [extension, iface] of Object.entries(bindings)) {
    if (iface.providerError) throw new Error(iface.providerError);
    const provider = iface.provider;
    if (!provider) continue;
    const file = provider.declaration.sources?.javascript?.[0];
    if (!file) continue;
    const entry = resolve(dirname(provider.file), file);
    if (!statSync(entry, { throwIfNoEntry: false })?.isFile()) {
      throw new Error(`bake-implementation-missing: ${provider.name} declares ${file} as its web JavaScript, and ${entry} is not a file; restore it or reinstall ${provider.name}`);
    }
    out.set(extension, entry);
  }
  return out;
}
