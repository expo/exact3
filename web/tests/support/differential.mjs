export const findingKey = row => [row.cause, row.fixture, row.mode].join('/');
export const identical = (actual, expected) => JSON.stringify(actual) === JSON.stringify(expected);

// Preserve the seed of the shortest prefix for each distinct observable.
export function shortest(rows) {
  const found = new Map();
  for (const row of rows) {
    const key = findingKey(row);
    const previous = found.get(key);
    if (!previous || row.step < previous.step) found.set(key, row);
  }
  return [...found.values()].sort((a, b) => findingKey(a).localeCompare(findingKey(b)));
}

export const signature = ({cause, fixture, mode, seed, step}) => [cause, fixture, mode, seed, step];

export function audit(observed, awaited, subject) {
  const found = new Set(observed.map(row => JSON.stringify(row)));
  const expected = new Set(awaited.map(row => JSON.stringify(row)));
  const problems = [];
  if (expected.size !== awaited.length) problems.push(`Duplicate awaited ${subject} prefixes`);
  for (const key of found) if (!expected.has(key)) problems.push(`Unexpected ${subject} prefix ${key}`);
  for (const key of expected) if (!found.has(key)) problems.push(`Stale awaited ${subject} prefix ${key}`);
  return problems;
}

export function attach(source, anchor, substitute, expected) {
  const pattern = typeof anchor === 'string' ? new RegExp(RegExp.escape(anchor), 'g')
    : new RegExp(anchor.source, 'g');
  const count = [...source.matchAll(pattern)].length;
  if (count !== expected) throw new Error(`Expected ${expected} attachments for ${anchor}, found ${count}`);
  return source.replace(pattern, substitute);
}

export const once = (source, anchor, substitute) => attach(source, anchor, substitute, 1);

// Await Playwright before running a matcher so Bun can service browser I/O.
export const rejectionMessage = run => run.then(() => {
  throw Error('the seeded page passed');
}, error => error.message);

export function random(seed) {
  let word = (0x9e3779b9 ^ Math.imul(seed + 1, 0x85ebca6b)) >>> 0;
  return () => {
    word ^= word << 13;
    word ^= word >>> 17;
    word ^= word << 5;
    return word >>> 0;
  };
}

export const selectedSeed = (seed, count) => !seed.startsWith('seed:') || Number(seed.slice(5)) < count;

export function awaitedPrefixes(ledger) {
  return Object.entries(ledger).flatMap(([classification, causes]) => {
    if (classification !== 'PRODUCT' && classification !== 'UNDECIDED') {
      throw Error(`Resolve ${classification} findings in the comparison before recording them`);
    }
    return Object.values(causes).flat();
  });
}

export function pinnedFindings(rows, count) {
  const pinned = shortest(rows.filter(row => selectedSeed(row.seed, count)));
  const known = new Set(pinned.map(findingKey));
  return [...pinned, ...shortest(rows).filter(row => !known.has(findingKey(row)))];
}

export function groupedFindings(rows, ledger, classify = () => 'UNDECIDED') {
  const known = new Map(Object.entries(ledger).flatMap(([classification,causes]) =>
    Object.entries(causes).flatMap(([cause,rows]) => rows.map(row => [JSON.stringify(row),[classification,cause]]))));
  const groups = {};
  for (const row of rows) {
    const entry = signature(row);
    const [classification,cause] = known.get(JSON.stringify(entry)) ?? [classify(row),row.cause];
    ((groups[classification] ??= {})[cause] ??= []).push(entry);
  }
  return groups;
}
