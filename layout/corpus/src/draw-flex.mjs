import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { gunzipSync, gzipSync } from "node:zlib";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: {
    seed: { type: "string", default: "1186" },
    count: { type: "string" },
    edges: { type: "boolean" },
    stack: { type: "boolean" },
    engine: { type: "string" },
    save: { type: "string" },
    replay: { type: "string" },
    cases: { type: "string" },
    shrink: { type: "boolean" },
    floor: { type: "string" },
    record: { type: "boolean" },
    "live-every": { type: "string" },
    table: { type: "string" },
  },
});
const count = Number(values.count ?? (values.edges || values.stack ? 4608 : 4096));
const seed = Number(values.seed);
const liveEvery = Number(values["live-every"] ?? 0);
if (!Number.isSafeInteger(count) || count < 1)
  throw Error("count must be a positive integer");
if (!Number.isSafeInteger(seed) || seed < 0 || seed > 0xffffffff)
  throw Error("seed must be an unsigned 32-bit integer");
if (values["live-every"] && (!Number.isSafeInteger(liveEvery) || liveEvery < 1 || !values.replay))
  throw Error("--live-every requires a positive stride and a replay");
const encode = JSON.stringify;

// A container is [direction, wrap, rtl, main, cross, gap, line gap,
// justify-content, align-content, items] and an item [basis, grow, shrink,
// minimum, maximum, cross]. Lengths are sixty-fourths of a pixel and a zero
// cross size, maximum or gap is not declared.
const FACTORS = [
  [1, 2, 3, 5, 7, 11, 13],
  [0.001, 1, 1000, 4096],
  [0.05, 0.1, 0.2, 0.3, 0.7, 1.5, 2.3],
  [0, 0.25, 1, 3, 1000],
];
function generate(seed, count) {
  let state = seed >>> 0;
  const random = (n) => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return Math.floor((state * n) / 0x100000000);
  };
  const pick = (a) => a[random(a.length)];
  const unique = new Set();
  // Shares of exactly half a unit, which no rounding rule shares out the
  // same way: the last of two growing items, the middle of three after the
  // last has taken its share, the last of two shrinking items, the last of
  // several equal items, and one unit among a thousand and two.
  const tie = (main, items) =>
    unique.add(
      encode([unique.size % 4, 0, (unique.size >> 2) % 2, main, 640, 0, 0, 0, 0, items.map((i) => [...i, 0, 0, 0])]),
    );
  const first = (from, to, halves) => {
    for (let free = from; free < to; free++) if (halves(free)) return free;
  };
  const nearest = (n, d) => Math.floor((2 * n + d) / (2 * d));
  for (let sum = 2; sum < 48; sum++)
    for (let w = 1; w < sum; w++) {
      const free = first(3000, 3000 + 4 * sum, (f) => (2 * f * w) % (2 * sum) === sum);
      if (free) tie(free, [[0, sum - w, 1], [0, w, 1]]);
    }
  for (let a = 1; a < 7; a++)
    for (let b = 1; b < 7; b++)
      for (let c = 1; c < 7; c++) {
        const free = first(5000, 5000 + 6 * (a + b + c), (f) => {
          const rest = f - nearest(f * c, a + b + c);
          return (2 * f * c) % (2 * (a + b + c)) !== a + b + c && (2 * rest * b) % (2 * (a + b)) === a + b;
        });
        if (free) tie(free, [[0, a, 1], [0, b, 1], [0, c, 1]]);
      }
  for (const b1 of [640, 1000, 1920, 3333])
    for (const b2 of [640, 960, 1111, 2560])
      for (const s1 of [1, 2, 3])
        for (const s2 of [1, 3, 5]) {
          const sum = s1 * b1 + s2 * b2;
          const over = first(200, b1 + b2 - 100, (d) => (2 * d * s2 * b2) % (2 * sum) === sum);
          if (over) tie(b1 + b2 - over, [[b1, 0, s1], [b2, 0, s2]]);
        }
  for (const n of [6, 10, 12, 14, 20])
    for (const near of [100, 1000, 5000, 20000, 40000])
      for (const k of [0, 1])
        tie(near - (near % n) + n / 2 + n * k, Array.from({ length: n }, () => [0, 1, 1]));
  for (let main = 21500; main < 21600; main++) tie(main, [[0, 1, 1], [0, 1000, 1], [0, 1, 1]]);
  while (unique.size < count) {
    const wrap = pick([0, 0, 0, 1, 1, 2]);
    const n = 1 + random(wrap ? 12 : 7);
    const gap = random(2) ? 0 : 1 + random(768);
    const grow = pick(FACTORS);
    const shrink = pick(FACTORS);
    let bases = 0;
    const items = [];
    for (let i = 0; i < n; i++) {
      const basis = random(10) ? random(6400) : 0;
      bases += basis;
      // A bound near the base freezes its item in an early round, one
      // farther away in a later round or never.
      const bound = (low) =>
        random(3) ? 0 : Math.max(low, basis + random(5120) - 2560);
      items.push([
        basis,
        pick(grow),
        pick(shrink),
        bound(0),
        bound(1),
        random(5) < 2 ? 0 : 128 + random(2432),
      ]);
    }
    const all = bases + gap * (n - 1);
    const main = wrap
      ? Math.max(...items.map((i) => i[0]), 64) + random(all >> 1)
      : Math.max(0, all + random(2 * (all >> 1) + 1024) - (all >> 1) - 512);
    if (main > 51200) continue;
    unique.add(
      encode([
        random(4),
        wrap,
        random(4) ? 0 : 1,
        main,
        random(3) ? 1280 + random(19200) : 0,
        gap,
        wrap && random(2) ? 1 + random(768) : 0,
        random(6),
        random(7),
        items,
      ]),
    );
  }
  return [...unique].slice(0, count).map((s) => JSON.parse(s));
}

// The edge family: single-line containers at the limits of the browser's
// arithmetic. A container is [direction, main, items] and an item [basis,
// padding, grow, shrink, minimum, maximum]: border-box lengths in units.
// The browser holds a declared length in single precision, 24 significant
// bits, up to 2^31 - 256 units, so a wider count of units is a basis less
// a main-start padding, and a capacity is a main size less a rigid item.
const LARGEST = 2 ** 31 - 256;
const declared = (n) => {
  const k = 2 ** Math.max(0, 8 - Math.clz32(n));
  const basis = Math.ceil(n / k) * k;
  return [basis, basis - n];
};
function edges(seed, count) {
  let state = seed >>> 0;
  const word = () => (state = (Math.imul(state, 1664525) + 1013904223) >>> 0);
  const random = (n) => Math.floor((word() * n) / 0x100000000);
  const pick = (a) => a[random(a.length)];
  // A factor of 24 significant bits: a power of two, one a place above or
  // below it, or a drawn significand.
  const factor = (e) =>
    Math.fround(
      pick([1, 1, 1 + 2 ** -23, 2 - 2 ** -23, 1.5, 1 + random(2 ** 23) / 2 ** 23, 1 + (1 + 2 * random(2 ** 22)) / 2 ** 23]) * 2 ** e,
    );
  const shuffle = (a) => {
    for (let i = a.length - 1; i > 0; i--) {
      const j = random(i + 1);
      [a[i], a[j]] = [a[j], a[i]];
    }
  };
  // The main size that leaves `free` units after the items' border boxes.
  const close = (items, free) => {
    const outer = items.reduce((s, i) => s + i[0], 0);
    if (outer + free < 0 || outer + free > LARGEST) return null;
    const [main, rigid] = declared(outer + free);
    if (rigid) items.splice(random(items.length + 1), 0, [rigid, 0, 0, 0, 0, 0]);
    return items.length > 8 || outer + rigid > LARGEST ? null : [random(4), main, items];
  };
  // A share of exactly half a unit in real arithmetic over a denominator
  // binary64 cannot hold: one item weighs 2^a, counters weigh m - 1 times
  // that, and terms near the sum's last place lie among them. A heavy last
  // item may take all but the tied units first. One draw in three keeps
  // every factor between 2^-20 and 2^20: there the terms are larger, only
  // their last bits fall under the sum's last place, and a counter is
  // short by what their leading bits add.
  const tie = () => {
    const growing = random(2) === 0;
    const m = pick([2, 2, 4, 8]);
    const near = random(3) === 0;
    const a = near ? 14 + random(4) : random(40) - 20;
    const top = a + Math.log2(m);
    const weights = [];
    for (let left = m - 1; left > 0; ) {
      const piece = left > 1 && random(2) ? 1 + random(left - 1) : left;
      weights.push([piece * 2 ** a, 26]);
      left -= piece;
    }
    if (near) {
      let part = 2 ** (a - 20);
      weights[0][0] -= part;
      for (let i = 1 + random(4); i > 0; i--) {
        const lead = 2 ** (top - 34 + random(7));
        part -= lead;
        weights.push([lead * (1 + (1 + 2 * random(4)) / 2 ** 23), 1]);
      }
      weights.push([part, 11]);
    } else if (random(3) === 0) {
      const part = 2 ** (a - pick([2, 3, 4, 20, 32]));
      weights[0][0] -= part;
      weights.push([part, 26]);
    }
    for (let i = near ? 0 : random(5); i > 0; i--) weights.push([factor(top - 53 + random(7) - 4), 3]);
    shuffle(weights);
    const after = random(3) ? [] : weights.splice(random(weights.length + 1)).filter((w) => w[1] === 3);
    weights.push([2 ** a, 26], ...after);
    let free = (m / 2) * pick([1, 1, 3, 5, 7]);
    if (!near && random(3) === 0) {
      const heavy = Math.fround((1 + random(1024) / 1024) * 2 ** (top + 8 + random(22)));
      weights.push([heavy, 18, 8]);
      free = Math.round((free * (heavy + m * 2 ** a)) / (m * 2 ** a)) + random(3) - 1;
    }
    if (free < 1 || free > 2 ** 30) return null;
    const items = [];
    for (const [w, spread, low = 0] of weights) {
      // A shrink weight is a factor times a base that is a power of two.
      const base = growing ? (random(3) ? 0 : random(4096)) : 2 ** (low + random(spread));
      const f = growing ? w : w / base;
      if (Math.fround(f) !== f || f === 0) return null;
      items.push(growing ? [...declared(base), f, random(2), 0, 0] : [...declared(base), random(2), f, 0, 0]);
    }
    return [close(items, growing ? free : -free), growing, weights];
  };
  // The tie of a second round: a far heavier item with a bound a unit or
  // two from its base freezes in the first.
  const frozenTie = () => {
    const [c, growing, weights] = tie() ?? [];
    if (!c) return null;
    const heaviest = Math.max(...weights.map((w) => w[0]));
    const g = 1 + random(3);
    const inner = growing ? random(4096) : 64 * (1 + random(64));
    const [basis, pad] = declared(inner);
    const heavy = Math.fround((heaviest * 2 ** (12 + random(8))) / (growing ? 1 : inner));
    const main = c[1] + (growing ? basis + g : basis - g);
    if (declared(main)[1] || c[2].length > 7) return null;
    const item = growing ? [basis, pad, heavy, 1, 0, basis + g] : [basis, pad, 1, heavy, basis - g, 0];
    return [c[0], main, c[2].toSpliced(random(c[2].length + 1), 0, item)];
  };
  // Factors that sum to one place below one, with terms under that place
  // which reach one only when they are added to each other first.
  const belowOne = () => {
    const growing = random(2) === 0;
    const factors = [1 - 2 ** -24, 2 ** -24 * (1 - 2 ** -24), 2 ** -48 * (1 - 2 ** -5)];
    if (random(4) === 0) factors.splice(2, 1, 2 ** -48 * (1 - 2 ** -4), 2 ** -53);
    for (let i = 1 + random(4); i > 0; i--) factors.push(factor(-54 - random(4)));
    shuffle(factors);
    const free = pick([1, 2, 3, 5, 64, 1000, 1 + random(2 ** 20), 2 ** 30, 1 + (word() >>> 2)]);
    const items = factors.map((f) => {
      const base = declared(growing ? (random(3) ? 0 : random(4096)) : 2 ** (20 + random(6)));
      return growing ? [...base, f, 1, 0, 0] : [...base, 1, f, 0, 0];
    });
    return close(items, growing ? free : -free);
  };
  // Shrink weights wider than binary64: one factor on bases of 28 to 31
  // bits, the tied base an m-th of their sum.
  const wideTie = () => {
    const m = pick([4, 4, 8]);
    const b = 2 ** 31 / m / 2 + 1 + 2 * random(2 ** 30 / m / 2 - 1);
    const f = factor(random(40) - 20);
    const first = m > 4 && random(2) ? 1 + random(m - 2) : m - 1;
    const bases = [first * b, (m - 1 - first) * b].filter(Boolean);
    shuffle(bases);
    return close([...bases, b].map((n) => [...declared(n), 0, f, 0, 0]), -(m / 2) * pick([1, 3, 5, 7]));
  };
  // Two to eight items with bases to 31 bits, factors spread to `spread`
  // binary places about `centre`, bounds that freeze, and free space from
  // one unit to all that fits.
  const general = (limit) => {
    const n = 2 + random(7);
    const growing = random(2) === 0;
    const spread = limit > 30 ? pick([60, 100, 126]) : pick([0, 2, 8, 24, 40, 53, 60]);
    const centre = limit > 30 ? pick([0, 0, 60, -60, 100, -100]) : pick([0, 0, -10, 10, 20, -20]);
    const place = () =>
      Math.max(-limit, Math.min(limit, centre + (random(3) ? random(2 * spread + 1) - spread : pick([-spread, spread]))));
    const one = () => (random(12) ? factor(place()) : 0);
    const items = [];
    let room = LARGEST - 2 ** 20;
    let hypothetical = 0;
    for (let i = 0; i < n; i++) {
      const kind = random(8);
      const drawn =
        kind === 0 ? random(4)
        : kind === 1 ? random(4096)
        : kind === 2 ? 2 ** random(31)
        : kind === 3 ? 2 ** (1 + random(30)) - 1 - random(4)
        : kind === 4 ? 2 ** random(31) + 1 + random(16)
        : word() >>> random(12);
      const inner = Math.max(0, Math.min(drawn, Math.floor((room / (n - i)) * (1 + random(2)))));
      const [basis, pad] = declared(inner);
      if (basis > room) continue;
      room -= basis;
      const bound = (low) => {
        if (random(4)) return 0;
        const near = inner + (random(2) ? 1 : -1) * pick([1, 2, 64, 4096, 2 ** 20, inner >> 1]);
        return declared(Math.min(LARGEST, Math.max(low, near) + pad))[0];
      };
      const item = [basis, pad, one(), one(), bound(0), bound(1)];
      items.push(item);
      const lo = Math.max(0, item[4] - pad);
      const hi = item[5] ? Math.max(0, item[5] - pad) : Infinity;
      hypothetical += Math.max(Math.min(inner, hi), lo) - inner;
    }
    const by = pick([1, 1, 2, 3, 4, 5, 7, 1 + random(64), 1 + random(4096), 1 + random(2 ** 20), 1 + (word() >>> 2), 1 + (word() >>> 1)]);
    const outer = items.reduce((s, i) => s + i[0], 0) + Math.max(0, hypothetical);
    if (items.length < 2 || outer + 256 > LARGEST) return null;
    return close(items, hypothetical + (growing ? by : -by));
  };
  const quarter = 0.25 + 9 * 2 ** -25;
  const unique = new Set([
    // One unit to lose among weights that sum to 2^33 + 27 * 2^-25.
    encode([0, 131074, [[65535, 0, 0, 65537, 0, 0], [1, 0, 0, quarter, 0, 0], [1, 0, 0, quarter, 0, 0], [1, 0, 0, quarter, 0, 0], [1, 0, 0, 0.25, 0, 0], [65536, 0, 0, 65536, 0, 0]]]),
    // Bases of 2^28 + 11 and 2^30 - 3 units whose weights' product and sum
    // exceed 53 bits, losing 78,289,914 units.
    encode([0, 1263887488, [[90, 0, 0, 0, 0, 0], [268435488, 21, 0, 602931.1875, 0, 0], [1073741824, 3, 0, 524288.0625, 0, 0]]]),
  ]);
  for (let k = 0; unique.size < count; k++) {
    const kind = k % 16;
    const c =
      kind < 5 ? tie()?.[0]
      : kind < 8 ? frozenTie()
      : kind < 10 ? belowOne()
      : kind < 12 ? wideTie()
      : general(kind < 15 ? 30 : 126);
    if (c) unique.add(encode(c));
  }
  return [...unique].map((s) => JSON.parse(s));
}

// A growing edge container the stack path admits once each item declares
// a zero main-axis minimum (a minimum of -1): no bound, factors that do not
// sum below one in CSS order, and free space to share.
function stackable([dir, main, items]) {
  const grows = items.reduce((sum, item) => sum + item[2], 0);
  const outer = items.reduce((sum, item) => sum + item[0], 0);
  if (items.some((item) => item[4] || item[5]) || (grows > 0 && grows < 1) || outer >= main)
    return null;
  return [dir, main, items.map((item) => item.with(4, -1))];
}

// The authored first round of each line: its free space after the limit
// below a factor sum of one, the flexible items' weights in thousandths,
// and whether a share or the space
// `justify-content` puts between or around items leaves a fraction.
function firstRound([, wrap, , main, cross, gap, lineGap, justify, align, items]) {
  // The spaces a positive free space is divided into, by keyword.
  const divisors = (kind, n) => [1, 1, 2, n - 1, 2 * n, n + 1][kind] || 1;
  const hyp = (i) => Math.max(i[3], i[4] ? Math.min(i[0], i[4]) : i[0]);
  const lines = [[]];
  let used = 0;
  for (const item of items) {
    const line = lines.at(-1);
    const next = used + (line.length ? gap : 0) + hyp(item);
    if (wrap && line.length && next > main) {
      lines.push([item]);
      used = hyp(item);
    } else {
      line.push(item);
      used = next;
    }
  }
  const rounds = lines.map((line) => {
    const gaps = gap * (line.length - 1);
    const growing = line.reduce((s, i) => s + hyp(i), gaps) < main;
    const flexible = line.filter(
      (i) => i[growing ? 1 : 2] && (growing ? i[0] <= hyp(i) : i[0] >= hyp(i)),
    );
    const weights = flexible.map(
      (i) => BigInt(Math.round(i[growing ? 1 : 2] * 1000)) * (growing ? 1n : BigInt(i[0])),
    );
    let free = BigInt(
      line.reduce((s, i) => s - (flexible.includes(i) ? i[0] : hyp(i)), main - gaps),
    );
    // Factors that sum below one, added in CSS order as the browser holds
    // them, share out only that part of the free space, toward zero.
    const factors = flexible.reduce((s, i) => s + Math.fround(i[growing ? 1 : 2]), 0);
    const part = BigInt(Math.trunc(Number(free) * factors));
    if (factors < 1 && (part < 0n ? -part : part) < (free < 0n ? -free : free)) free = part;
    const sum = weights.reduce((s, w) => s + w, 0n);
    return {
      free,
      sum,
      weights,
      fraction: sum ? weights.some((w) => (free * w) % sum) : free > 0n && free % BigInt(divisors(justify, line.length)) !== 0n,
    };
  });
  // `align-content` has `stretch` before the keywords it shares with
  // `justify-content`, and `stretch` gives every line an equal part.
  const free = lines.reduce(
    (s, line) => s - Math.max(...line.map((i) => i[5])),
    cross - lineGap * (lines.length - 1),
  );
  const packed = wrap && cross && free > 0 && free % (align ? divisors(align - 1, lines.length) : lines.length) !== 0;
  return { rounds, packed };
}
// Whether the authored first round leaves a fraction of a unit: a share of
// the free space of a line, or the space `justify-content` or
// `align-content` puts between or around items or lines.
const remainder = (c) => {
  const { rounds, packed } = firstRound(c);
  return packed || rounds.some((r) => r.fraction);
};
// Whether a share of the authored first round is exactly half a unit. A
// share is the space left times its weight over the weights left, last
// item first; one that is not a half goes to the nearest unit.
const half = (c) =>
  firstRound(c).rounds.some(({ free, sum, weights }) => {
    for (const w of weights.toReversed()) {
      if (w === 0n) continue;
      const twice = 2n * free * w;
      if (twice % (2n * sum) === sum || twice % (2n * sum) === -sum) return true;
      const away = twice < 0n ? -sum : sum;
      free -= (twice + away) / (2n * sum);
      sum -= w;
    }
    return false;
  });

// The browser returns a rectangle in single precision, exact to 262,144
// px. `wide` reads each corner of a box through an empty positioned child
// moved back by a multiple of 16 px near the corner's approximate place:
// the offsets add in layout units, so the child's own rectangle is small
// and exact, and the corner is that reading plus the move.
function capture(docs, wide) {
  const observe = (docs, wide) => {
    const main = document.querySelector("main");
    const rect = (box) => {
      const r = box.getBoundingClientRect();
      return [r.x, r.y, r.width, r.height];
    };
    const corners = (boxes) => {
      const near = (v) => Math.max(-33554400, Math.min(33554400, Math.round(v / 16) * 16));
      const probes = boxes.map((box) => {
        const [x, y, w, h] = rect(box);
        const by = [x, y, x + w, y + h].map(near);
        box.style.position = "relative";
        const corner = (place) => {
          const probe = document.createElement("i");
          probe.style.cssText = "position:absolute;width:0;height:0;" + place;
          box.append(probe);
          return probe;
        };
        return [corner(`left:${-by[0]}px;top:${-by[1]}px`), corner(`right:${by[2]}px;bottom:${by[3]}px`), by];
      });
      return probes.map(([first, last, by]) => {
        const [x, y] = rect(first);
        const [r, b] = rect(last);
        return [x + by[0], y + by[1], r + by[2] - x - by[0], b + by[3] - y - by[1]];
      });
    };
    return docs.map((doc) => {
      main.innerHTML = doc;
      const boxes = [...main.querySelectorAll("[data-box]")];
      return (wide ? corners(boxes) : boxes.map(rect)).map((r) => r.map((n) => n * 64));
    });
  };
  const args = encode(docs).replaceAll("<", "\\u003c") + "," + Boolean(wide);
  const html = `<!doctype html><meta charset=utf-8><style>html,body{margin:0}</style><main></main><script>onload=()=>{const out=document.createElement("pre");out.id="readings";out.textContent=JSON.stringify((${observe})(${args}));document.body.replaceChildren(out)}</script>`;
  return JSON.parse(readings(html));
}
const readings =
  !values.replay || values.shrink || liveEvery
    ? (await import("../../parity/browser-page.mjs")).readings
    : null;

function executable() {
  const build = Bun.spawnSync(
    // The stack set reads the path counter, which only a build with debug
    // assertions has.
    ["cargo", "test", "--offline", "--locked", ...(values.stack ? [] : ["--release"]), "-p", "exact-layout-corpus", "--bin", "exact-layout-corpus", "--no-run", "--message-format=json"],
    { stderr: "inherit" },
  );
  if (build.exitCode) throw Error("flex reader build failed");
  return build.stdout
    .toString()
    .trim()
    .split("\n")
    .map((s) => JSON.parse(s))
    .findLast((r) => r.executable)?.executable;
}
const engine = values.engine ?? executable();
function run(cases) {
  const res = Bun.spawnSync(
    [engine, "--ignored", "--exact", "controls::drawn_flex::drawn_records", "--nocapture", "--test-threads=1"],
    { stdin: Buffer.from(cases.map((c) => encode(c)).join("\n") + "\n") },
  );
  if (res.exitCode)
    throw Error("flex reader failed: " + res.stderr.toString().slice(-1500));
  const rows = res.stdout
    .toString()
    .split("\n")
    .flatMap((s) =>
      s.includes("DRAW ") ? [JSON.parse(s.slice(s.indexOf("DRAW ") + 5))] : [],
    );
  if (rows.length !== cases.length) throw Error("incomplete engine reading");
  return rows;
}
// Sizes are read before positions, so a share names itself and not the
// item it moves.
const wide = (c) => c.length === 3;
const boxes = (c) => c.at(-1).length + 1;
// A reading is one rectangle of four numbers for the container and for
// each item. A saved reading of any other shape is not a difference: the
// replay stops.
function whole(c, reading) {
  if (reading.length !== boxes(c) || reading.some((r) => r?.length !== 4 || !r.every(Number.isFinite)))
    throw Error("a reading without one rectangle for each box of " + encode(c));
  return reading;
}
function difference(c, expected, actual) {
  if (actual.error || actual.length !== boxes(c)) return "reading";
  const column = c[0] >= 2;
  for (const field of column ? [3, 2, 1, 0] : [2, 3, 0, 1])
    for (let i = 0; i < expected.length; i++)
      if (expected[i][field] !== actual[i]?.[field])
        return [
          column ? "column" : "row",
          !wide(c) && c[1] ? "wrap" : "nowrap",
          i ? "item" : "container",
          (field % 2 === 0) !== column ? "main" : "cross",
          field < 2 ? "position" : "size",
        ].join(" ");
  return "";
}
const lines = (path) =>
  (path.endsWith(".gz") ? gunzipSync(readFileSync(path)) : readFileSync(path))
    .toString()
    .trimEnd()
    .split("\n")
    .map((s) => JSON.parse(s));
const saved = new Map();
for (const r of values.replay ? lines(values.replay) : []) {
  if (saved.has(encode(r.c))) throw Error("two saved readings for " + encode(r.c));
  saved.set(encode(r.c), whole(r.c, r.browser));
}
const cache = new Map();
function read(cases) {
  const missing = [
    ...new Map(
      cases.filter((c) => !cache.has(encode(c))).map((c) => [encode(c), c]),
    ).values(),
  ];
  for (let i = 0; i < missing.length; i += 256) {
    const chunk = missing.slice(i, i + 256);
    const current = run(chunk);
    const recorded = chunk.every((c) => saved.has(encode(c)));
    if (!recorded && !readings) throw Error("container missing from the replay");
    const browser = recorded
      ? chunk.map((c) => saved.get(encode(c)))
      : capture(current.map((r) => r[0]), wide(chunk[0])).map((r, j) => whole(chunk[j], r));
    for (let j = 0; j < chunk.length; j++)
      cache.set(encode(chunk[j]), {
        c: chunk[j],
        browser: browser[j],
        head: difference(chunk[j], browser[j], current[j][1]),
        actual: current[j][1],
        paths: current[j][2],
      });
  }
  return cases.map((c) => cache.get(encode(c)));
}
// Without an item, or with one declaration at its initial value.
function reductions(c) {
  const result = [];
  const at = c.length - 1;
  const items = c[at];
  const put = (i, v) => c[i] !== v && result.push(c.with(i, v));
  for (const i of wide(c) ? [0] : [1, 2, 4, 5, 6, 7, 8]) put(i, 0);
  const resets = wide(c)
    ? [[1, 0], [2, 0], [2, 1], [3, 1], [4, 0], [5, 0]]
    : [[1, 0], [1, 1], [2, 1], [3, 0], [4, 0], [5, 0]];
  for (let k = 0; k < items.length; k++) {
    if (items.length > 1) result.push(c.with(at, items.toSpliced(k, 1)));
    for (const [i, v] of resets)
      if (items[k][i] !== v) result.push(c.with(at, items.with(k, items[k].with(i, v))));
  }
  return result;
}
function minimize(rows) {
  const best = new Map();
  for (const r of rows.filter((r) => r.head)) {
    const prev = best.get(r.head);
    if (!prev || encode(r.c).length < encode(prev).length) best.set(r.head, r.c);
  }
  for (let progress = true; progress; ) {
    progress = false;
    const moves = [...best].map(([k, c]) => [k, reductions(c)]);
    read(moves.flatMap(([, cs]) => cs));
    for (const [k, cs] of moves)
      for (const c of cs)
        if (
          encode(c).length < encode(best.get(k)).length &&
          cache.get(encode(c)).head === k
        ) {
          best.set(k, c);
          progress = true;
        }
  }
  for (const [kind, c] of [...best].sort()) {
    const r = cache.get(encode(c));
    console.log(encode({ kind, shortest: c, browser: r.browser, engine: r.actual }));
  }
}

const cases = values.cases
  ? lines(values.cases).map((r) => r.c ?? r)
  : values.stack
    ? edges(seed, count).map(stackable).filter(Boolean)
    : (values.edges ? edges : generate)(seed, count);
// A replay reads no container the capture does not hold.
for (const c of values.replay ? cases : [])
  if (!saved.has(encode(c))) throw Error("no saved reading for " + encode(c));
const rows = read(cases);
// Each line of a stack container takes the stack path, by the counter of
// the reader's lines of each path.
for (const r of values.stack ? rows : [])
  if (!(r.paths?.[0] > 0 && r.paths[1] === 0))
    throw Error("not read through the stack path: " + encode(r.c) + " " + encode(r.paths ?? null));
if (values.save)
  writeFileSync(
    values.save,
    gzipSync(rows.map((r) => encode({ c: r.c, browser: r.browser })).join("\n") + "\n", { level: 9 }),
  );
// The table the flex crate reads on each target it is built for: the
// first two edge containers and every eighth, each item with its factors
// as single-precision bits and its measured main size.
if (values.table) {
  const bits = (f) => new Uint32Array(new Float32Array([f]).buffer)[0].toString(16);
  const line = ({ c, browser }) =>
    [c[0] + " " + c[1], ...c[2].map((item, k) => [item[0], item[1], bits(item[2]), bits(item[3]), item[4], item[5], browser[k + 1][c[0] >= 2 ? 3 : 2]].join(" "))].join("\t");
  writeFileSync(values.table, rows.filter((r, i) => wide(r.c) && (i === 1 || i % 8 === 0)).map(line).join("\n") + "\n");
}
const matched = rows.map((r) => !r.head);
const kinds = {};
for (const r of rows) if (r.head) kinds[r.head] = (kinds[r.head] ?? 0) + 1;
console.log(
  encode({
    seed,
    count: rows.length,
    remainder: cases.filter((c) => !wide(c) && remainder(c)).length,
    halves: cases.filter((c) => !wide(c) && half(c)).length,
    matched: matched.filter(Boolean).length,
    differs: kinds,
    digest: createHash("sha256").update(encode(matched)).digest("hex"),
  }),
);
if (values.shrink) minimize(rows);
if (liveEvery) {
  const sample = rows.filter((_, i) => i % liveEvery === 0);
  const live = capture(run(sample.map((r) => r.c)).map(([html]) => html), wide(sample[0].c));
  for (const [j, row] of sample.entries())
    if (encode(live[j]) !== encode(row.browser))
      throw Error("stale live sample for " + encode(row.c));
  console.log(encode({ seed, live: sample.length }));
}
if (values.floor) {
  const bits = (flags) =>
    Array.from({ length: Math.ceil(flags.length / 4) }, (_, i) =>
      [0, 1, 2, 3].reduce((n, b) => n | (flags[4 * i + b] ? 1 << b : 0), 0).toString(16),
    ).join("");
  const floor = values.record && !Bun.file(values.floor).size ? "" : readFileSync(values.floor, "utf8").trim();
  if (floor && floor.length !== Math.ceil(cases.length / 4))
    throw Error("wrong container floor length");
  for (let i = 0; i < rows.length && floor; i++)
    if (parseInt(floor[i >> 2], 16) & (1 << (i % 4)) && !matched[i])
      throw Error("lost container " + i + " " + encode(rows[i].c));
  if (values.record) writeFileSync(values.floor, bits(matched) + "\n");
}
