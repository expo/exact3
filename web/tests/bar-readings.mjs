import { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { withLock } from '../serve/build-lock.mjs';

export const barPath = fileURLToPath(new URL('../../apps/web-fixture/bar.toml', import.meta.url));
export const readingsPath = fileURLToPath(new URL('../../apps/web-fixture/bar-readings.toml', import.meta.url));
export const inputKinds = ['keyboard-cold', 'pointer-cold', 'keyboard-warm', 'pointer-warm'];
export const loadMetrics = ['lcp', 'cls', 'parse_ms', 'evaluation_ms'];

export function readBar(path = barPath) {
  return Bun.TOML.parse(readFileSync(path, 'utf8'));
}

export function writeAtomically(path, content) {
  const target = path instanceof URL ? fileURLToPath(path) : resolve(path);
  const temporary = mkdtempSync(resolve(dirname(target), '.bar-write-'));
  try {
    const file = resolve(temporary, 'reading');
    writeFileSync(file, content);
    renameSync(file, target);
  } finally { rmSync(temporary, { recursive: true, force: true }); }
}

export function replaceReadingTables(path, changes) {
  const lock = fileURLToPath(new URL('../../target/bar-readings.lock', import.meta.url));
  mkdirSync(dirname(lock), { recursive: true });
  withLock(lock, () => {
    const source = readFileSync(path, 'utf8');
    const replacements = typeof changes === 'function' ? changes(Bun.TOML.parse(source)) : changes;
    const pending = new Map(replacements);
    const header = /^\[\[?\w+(?:\.(?:\w+|"[0-9a-f]{16}"))*\]\]?$/;
    const blocks = source.split(new RegExp(`(?=${header.source})`, 'm'));
    const next = blocks.map((block, index) => {
      const name = header.exec(block.split('\n', 1)[0])?.[0].replaceAll(/[[\]"]/g, '');
      if (!replacements.has(name)) return block;
      const replacement = pending.get(name);
      pending.delete(name);
      return replacement === undefined ? '' : replacement.trimEnd() + (index === blocks.length - 1 ? '\n' : '\n\n');
    });
    const kept = next.join('');
    const addition = [...pending.values()].map(block => block.trimEnd()).join('\n\n');
    const result = kept + (addition ? (kept && !kept.endsWith('\n') ? '\n' : '') + addition + '\n' : '');
    Bun.TOML.parse(result);
    if (result !== source) writeAtomically(path, result);
  });
}

function toml(value) {
  if (typeof value !== 'object') return JSON.stringify(value);
  if (Array.isArray(value)) return '[' + value.map(toml).join(', ') + ']';
  return '{ ' + Object.entries(value).map(([key, value]) => `${JSON.stringify(key)} = ${toml(value)}`).join(', ') + ' }';
}

function lines(record) {
  return Object.entries(record).map(([key, value]) => `${JSON.stringify(key)} = ${toml(value)}`);
}

const rounded = value => Math.round(value * 1000) / 1000;

export function interactionPhases({ events }) {
  const event = events.reduce((last, current) =>
    !last || current.duration > last.duration || current.duration === last.duration && current.processingEnd > last.processingEnd
      ? current : last, null);
  const { timeStamp, processingStart, processingEnd, duration } = event ?? {};
  if (![timeStamp, processingStart, processingEnd, duration].every(Number.isFinite) ||
      processingStart < timeStamp || processingEnd < processingStart) throw Error('Missing or unordered Event Timing timestamps');
  return { input_delay_ms: rounded(processingStart - timeStamp), processing_ms: rounded(processingEnd - processingStart),
    presentation_wait_ms: rounded(Math.max(0, timeStamp + duration - processingEnd)) };
}

export function labHostKey({ hardware, os }) {
  return createHash('sha256').update(JSON.stringify([hardware, os])).digest('hex').slice(0, 16);
}

export function selectLabHost(table, host, { firstRecord = false } = {}) {
  const lab = table.lab?.[labHostKey(host)];
  if (lab?.record?.hardware === host.hardware && lab?.record?.os === host.os) {
    if (firstRecord) throw Error('Lab host already recorded; use --record without --first-record');
    return lab;
  }
  if (firstRecord && !lab) return undefined;
  throw Error('Missing reading for this hardware and OS; run the full bar with --record --first-record');
}

export function timingVerdict(row, previous, measures, host, { lab = false, record = false, firstRecord = false } = {}) {
  const label = `${row.route}/${row.profile}`;
  const failures = [], findings = [];
  const maxLcp = measures.lcp?.max_ms;
  if (row.profile === 'mobile_lab' && row.lcp?.median > maxLcp) {
    failures.push(`${label}: LCP ${row.lcp.median} > ${maxLcp}`);
  }
  if (!previous) {
    if (!firstRecord) failures.push(`${label}: no recorded reading`);
    return { failures, findings };
  }
  for (const metric of [...loadMetrics, ...inputKinds]) {
    const median = row[metric]?.median;
    if (median === undefined) continue;
    if (inputKinds.includes(metric) && row.samples?.length && row.samples.every(sample =>
      sample.interactions?.find(input => input.kind === metric)?.document_replaced === false)) continue;
    const retained = previous[metric]?.ceiling;
    const paired = metric === 'evaluation_ms' && row.profile === 'mobile_lab' && retained !== 0
      ? measures.evaluation[labHostKey(host)]?.mobile_lab_median_ms[row.route] : undefined;
    const ceiling = paired ?? retained;
    if (!Number.isFinite(ceiling)) {
      failures.push(`${label}/${metric}: missing ceiling`);
    } else if (median > ceiling) {
      const line = `${label}/${metric}: ${median} > ${ceiling}`;
      const zeroScript = ceiling === 0 && (metric === 'parse_ms' || metric === 'evaluation_ms');
      if (lab || record || metric === 'cls' || zeroScript) failures.push(line);
      else findings.push(`lab timing not judged: ${line}`);
    }
  }
  return { failures, findings };
}

export function timingFailures(row, previous, measures, host) {
  return timingVerdict(row, previous, measures, host, { lab: true }).failures;
}

function timingCeiling(metric, reading, retained, floors) {
  if ((metric === 'parse_ms' || metric === 'evaluation_ms') && reading.max === 0) return 0;
  const withMargin = rounded(reading.median + Math.max(reading.spread, floors[metric] ?? floors.inp));
  return Math.min(withMargin, retained?.ceiling ?? Infinity);
}

function labRow(table, row, retained, floors) {
  const { route, profile, samples, repeats } = row;
  const record = { route, profile };
  for (const metric of loadMetrics) {
    record[metric] = { ...row[metric], samples: samples.map(sample => sample[metric]), ceiling: timingCeiling(metric, row[metric], retained?.[metric], floors) };
  }
  for (const kind of inputKinds.filter(kind => row[kind])) {
    const inputs = samples.map(sample => sample.interactions.find(input => input.kind === kind));
    const phases = inputs.map(interactionPhases);
    record[kind] = { ...row[kind], samples: inputs.map(input => input.duration), ceiling: timingCeiling(kind, row[kind], retained?.[kind], floors),
      event_counts: inputs.map(input => input.event_count), outcomes: inputs.map(input => input.outcome),
      ...Object.fromEntries(Object.keys(phases[0]).map(key => [key, phases.map(phase => phase[key])])) };
  }
  record.repeat = {
    http_cache: repeats.map(reading => reading.second.cache),
    cache_lookup_ms: repeats.map(reading => reading.second.request_ms),
    network_requests: repeats.map(reading => reading.second.network_requests),
    transfer_bytes: repeats.map(reading => reading.second.transfer),
    bfcache: repeats.map(reading => reading.back.restored),
    persisted: repeats.map(reading => !!reading.back.persisted),
    browser_reasons: repeats.map(reading => (reading.back.cdp_reasons ?? []).map(item => item.reason).join(' ')),
    exact_owned_reasons: repeats.map(reading => reading.back.exact_owned_reasons.map(item => item.reason).join(' ')),
  };
  record.declared_checks = samples.map(sample => sample.declared_checks);
  record.route_code_requests = samples.map(sample => sample.code_requests.length);
  return [`[[${table}.reading]]`, ...lines(record)].join('\n');
}

export function recordLab(path, receipt, revision, { firstRecord = false, measures = readBar().measures } = {}) {
  if (receipt.failures.length) throw Error('Cannot record a lab run with failures');
  const key = labHostKey(receipt);
  const table = `lab.${key}`;
  const header = `lab.${JSON.stringify(key)}`;
  const { date, browser, os, hardware, build_digest, samples_per_route_profile, documents, code, app_closure, readings } = receipt;
  replaceReadingTables(path, source => {
    const previous = selectLabHost(source, receipt, { firstRecord });
    const sameRow = (a, b) => a.route === b.route && a.profile === b.profile;
    const failures = (previous?.reading ?? []).filter(old => !readings.some(row => sameRow(old, row)))
      .map(row => `${row.route}/${row.profile}: missing reading`);
    const labRows = readings.map(row => {
      const retained = previous?.reading?.find(old => sameRow(old, row));
      if (previous) failures.push(...timingFailures(row, retained, measures, receipt));
      return labRow(header, row, retained, measures.lab_record.margin_floor);
    });
    if (failures.length) throw Error(failures.join('\n'));
    const meta = { ...previous?.record, date, browser, os, hardware, build_digest, revision, samples_per_route_profile,
      byte_documents: documents.length, repeat_samples_per_route_profile: samples_per_route_profile,
      timing_margin: 'See the lab timing ceiling rule in bar.toml.',
      hourly_validation: `${readings.reduce((n, row) => n + row.samples.length, 0)} lab samples, ` +
        `${readings.reduce((n, row) => n + row.samples.reduce((sum, sample) => sum + sample.interactions.length, 0), 0)} input readings and ` +
        `${readings.reduce((n, row) => n + row.repeats.length, 0)} repeat/Back pairs pass the lab bar.`,
    };
    const bytes = ({ raw, brotli, script, script_brotli }) => ({ raw, brotli, script, script_brotli });
    const byteRows = [`[${header}.byte_reading]`, 'app = ' + toml(bytes(app_closure)), 'documents = [',
      ...documents.map(row => '  ' + toml({ document: row.document, ...bytes(row) }) + ','), ']', 'code = [',
      ...code.map(row => '  ' + toml({ name: row.name, ...bytes(row) }) + ','), ']'].join('\n');
    return new Map([
      [`${table}.record`, [`[${header}.record]`, ...lines(meta)].join('\n')],
      [`${table}.reading`, labRows.join('\n\n')],
      [`${table}.byte_reading`, byteRows],
    ]);
  });
}
