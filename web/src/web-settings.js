const persistedValues = new Map();
function fitsSetting(text) {
  return text.length <= 16384 && new TextEncoder().encode(text).length <= 16384;
}
function persistHydrate(index, initial) {
  const row = PERSIST_SLOTS.find(r => r[0] === index);
  if (!row) return initial;
  const [, key, decode, imports] = row;
  const stable = key.startsWith('exact:settings:');
  let value = initial;
  try {
    const storage = globalThis.localStorage;
    function decoded(raw, path, legacy = false) {
      if (raw === null || (stable && !legacy && !fitsSetting(raw))) return undefined;
      try {
        let item = JSON.parse(raw);
        /*legacy{*/for (const field of path) {
          if (item === null || typeof item !== 'object' || !Object.hasOwn(item, field)) return undefined;
          item = item[field];
        }/*}else{*//*}legacy*/
        const result = decode(item);
        if (result === undefined) return undefined;
        /*legacy{*/if (legacy && !fitsSetting(JSON.stringify(result))) return undefined;/*}else{*//*}legacy*/
        return result;
      } catch { return undefined; }
    }
    const current = storage.getItem(key);
    if (current !== null) {
      const choice = decoded(current, []);
      if (choice !== undefined) value = choice;
    } else if (stable) {
      let imported = decoded(storage.getItem(key + ':import'), []);
      /*legacy{*/if (imported === undefined) {
        for (const [source, path] of imports) {
          const candidate = decoded(storage.getItem(source), path, true);
          if (candidate === undefined) continue;
          imported = candidate;
          // A choice made concurrently by another page always owns the primary key.
          try { storage.setItem(key + ':import', JSON.stringify(candidate)); } catch {}
          break;
        }
      }/*}else{*//*}legacy*/
      if (imported !== undefined) value = imported;
    }
  } catch {}
  persistedValues.set(index, JSON.stringify(value));
  return value;
}
function persistSave() {
  const values = read();
  for (const [index, key] of PERSIST_SLOTS) {
    try {
      const json = JSON.stringify(values[index]);
      if (json === undefined) continue;
      if (key.startsWith('exact:settings:')) {
        if (!fitsSetting(json) || persistedValues.get(index) === json) continue;
      } else if (json.length > 65536) continue;
      globalThis.localStorage.setItem(key, json);
      persistedValues.set(index, json);
    } catch {}
  }
}
