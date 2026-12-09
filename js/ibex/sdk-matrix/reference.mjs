// Generate inputs for each platform unit and record node's own answers.
//
// node js/conformance/reference.mjs
//
// Writes traces/reference-<unit>.json: the cases (expressions over the
// unit's globals) and node's answer to each. tests/sdk_matrix.rs evaluates the
// same cases in the VM; each answer is equal or the VM refuses by name.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const directory = join(dirname(fileURLToPath(import.meta.url)), "traces");
const q = JSON.stringify;

const BASES = ["https://a.example/b/c/d?q=1#f", "http://a.example", "wss://h.example:443/x/", "ws://h.example:8080/a/b"];
const RELATIVES = [
  "", ".", "..", "../..", "./x", "../x/../y", "/abs", "//other.example/p", "?q2", "#f2", "x y", "x%20y",
  "%2e%2E/z", "a/./b/../c", "a/b/..", "a/b/.", "\\back\\slash", "https://u:p@h.example:8080/p?x=1#h",
  "HTTP://UPPER.EXAMPLE/", "http://h.example:80/", "https://h.example:0443/", "mailto:x", "https://[::1]/",
  "https://bücher.example/", "https://h.example/é?é#é", "https://h.example/?a=b c&d=%zz", "https://h.example/%7e",
  "https://127.0.0.1/", "https://0x7f.1/", "https://h.example:65536/", "http://", "ws://h.example/p#frag",
  " https://h.example/  ", "https://h.example/\t\nx", "https://h.example/a?b?c", "https://h.example/a#b#c",
  "https://h.example/a b/<c>/{d}/`e`", "https://h.example/?'\"<>", "https:h.example/x", "http:/x", "ftp://h.example/",
  "https://h.example/\ud800", "https://H.Example./", "https://h.example/a/%2e%2e/b", "https://h.example/?a=%F0%9F%9A%80",
];
const QUERIES = ["a=1&b=2", "a=1&a=2", "+%20", "a=%zz", "=x", "x=", "&&a&&", "é=ü", "a=b=c", "%F0%9F%9A%80", "%ED%A0%80", "?x=1", "a+b=c+d", "%2B=%26"];

const units = {
  url: [
    ...BASES.flatMap(base => RELATIVES.map(relative =>
      `(u => [u.href, u.origin, u.protocol, u.username, u.password, u.host, u.hostname, u.port, u.pathname, u.search, u.hash, [...u.searchParams].join("|")])(new URL(${q(relative)}, ${q(base)}))`)),
    ...RELATIVES.map(input => `new URL(${q(input)}).href`),
    ...QUERIES.flatMap(query => [
      `(p => [[...p].join("|"), String(p), p.size])(new URLSearchParams(${q(query)}))`,
      `(u => { u.searchParams.append("k", "v w&x"); return u.href; })(new URL(${q("https://h.example/p?" + query)}))`,
      `(u => { u.searchParams.sort(); return [u.search, u.href]; })(new URL(${q("https://h.example/p?" + query + "&0=z")}))`,
      `(u => { u.search = ${q(query)}; return [u.href, [...u.searchParams].join("|")]; })(new URL("https://h.example/p#h"))`,
    ]),
    `(p => { p.set("a", "3"); p.delete("b"); return [String(p), p.has("a"), p.has("a", "3"), p.getAll("a").join()]; })(new URLSearchParams("a=1&b=2&a=2"))`,
    `String(new URLSearchParams([["a", "1"], ["b", "\\ud800"]]))`,
    `String(new URLSearchParams({x: "1 2", y: "é"}))`,
    `(u => { u.pathname = "/a b/../c"; u.hash = "x y"; return u.href; })(new URL("https://h.example/p?q"))`,
    `(u => { u.protocol = "wss"; return [u.href, u.port]; })(new URL("https://h.example:443/"))`,
    `URL.canParse("../x", "https://h.example/a/b")`,
    `URL.canParse("nope")`,
    `JSON.stringify({u: new URL("https://h.example/a?b")})`,
  ],
  utf8: [
    ...["", "a", "é", "€", "🚀", "\ud800", "\udc00", "a\ud800b", "🚀", "￿", "\u0080", "߿", "ࠀ", "􏿿", "\ud800\ud800", "﻿a"]
      .map(text => `Array.from(new TextEncoder().encode(${q(text)}))`),
    ...[
      [0x7f], [0x80], [0xc2, 0x80], [0xc1, 0xbf], [0xdf, 0xbf], [0xe0, 0xa0, 0x80], [0xe0, 0x9f, 0xbf], [0xed, 0x9f, 0xbf],
      [0xed, 0xa0, 0x80], [0xef, 0xbf, 0xbf], [0xf0, 0x90, 0x80, 0x80], [0xf0, 0x8f, 0xbf, 0xbf], [0xf4, 0x8f, 0xbf, 0xbf],
      [0xf4, 0x90, 0x80, 0x80], [0xf5], [0xff], [0xe0, 0x80], [0xe2, 0x82], [0xf0, 0x9f, 0x9a], [0xf0, 0x9f, 0x9a, 0x41],
      [0xef, 0xbb, 0xbf, 0x41], [0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf], [0xef, 0xbb], [0x41, 0xef, 0xbb, 0xbf], [0xc0, 0x80],
      [0xe0, 0x80, 0x80], [0xf8, 0x88, 0x80, 0x80, 0x80], [0x80, 0x80, 0x41], [],
    ].flatMap(bytes => [
      `Array.from(new TextDecoder().decode(new Uint8Array(${q(bytes)})), c => c.codePointAt(0))`,
      `Array.from(new TextDecoder("utf-8", {ignoreBOM: true}).decode(new Uint8Array(${q(bytes)})), c => c.codePointAt(0))`,
      `Array.from(new TextDecoder("utf-8", {fatal: true}).decode(new Uint8Array(${q(bytes)})), c => c.codePointAt(0))`,
    ]),
    ...["utf-8", "UTF8", " utf-8 ", "unicode-1-1-utf-8", "latin1", "utf-16le", "x-unicode20utf8", "utf-9"]
      .map(label => `(d => [d.encoding, d.fatal, d.ignoreBOM])(new TextDecoder(${q(label)}))`),
    `new TextDecoder().decode(new Uint8Array([0x61, 0x62]).buffer)`,
    `new TextDecoder().decode(new DataView(new Uint8Array([0x61, 0x62, 0x63]).buffer, 1))`,
    `new TextDecoder().decode()`,
    `new TextDecoder().decode(new Uint8Array([0xe2]), {stream: true})`,
    `new TextEncoder().encoding`,
  ],
  headers: [
    `[...new Headers([["B", "2"], ["a", "1"], ["A", "3"]])].join("|")`,
    `[...new Headers({"X-Z": " v ", "y": "\\t1\\t"})].join("|")`,
    `(h => { h.append("Set-Cookie", "a=1"); h.append("set-cookie", "b=2"); h.append("x", "1"); h.append("X", "2"); return [[...h].join("|"), h.getSetCookie().join(), h.get("set-cookie"), h.get("x")]; })(new Headers())`,
    `new Headers().get("missing")`,
    `new Headers([["a b", "1"]])`,
    `new Headers([["a", "x\\ny"]])`,
    `new Headers([["a", "é"]]).get("a")`,
    `new Headers([["a", "€"]])`,
    `new Headers([["a", "1", "2"]])`,
    `new Headers(null)`,
    `new Headers(new Headers({b: "2", a: "1"})).get("A")`,
    `(h => { h.delete("A"); return [h.has("a"), h.has("B")]; })(new Headers({a: "1", b: "2"}))`,
    `(h => { const seen = []; h.forEach((v, k) => seen.push(k + "=" + v)); return seen.join(); })(new Headers({b: "2", a: "1"}))`,
    `[...new Headers({b: "2", a: "1"}).keys()].join()`,
    `[...new Headers({b: "2", a: "1"}).values()].join()`,
    `new Headers({a: "1"}).has("é")`,
  ],
  response: [
    `(r => [r.status, r.ok, r.statusText, [...r.headers].join("|"), r.type, r.url, r.redirected, r.bodyUsed])(new Response("x", {status: 201, statusText: "Created", headers: {a: "1"}}))`,
    `new Response("x", {status: 199})`,
    `new Response("x", {status: 600})`,
    `[...new Response(null).headers].join("|")`,
    `[...new Response("").headers].join("|")`,
    `[...new Response("x", {headers: {"content-type": "a/b"}}).headers].join("|")`,
    `new Response().status`,
  ],
};

// Timer programs: each logs callbacks in the order node's real timers run
// them; the VM runs them on a virtual clock.
const TIMERS = [
  `setTimeout(log, 40, "a"); setTimeout(log, 20, "b"); setTimeout(log, 20, "c"); setTimeout(log, 0, "d");`,
  `const t = setTimeout(log, 20, "x"); setTimeout(log, 40, "y"); clearTimeout(t);`,
  `const t = setTimeout(log, 20, "x"); setTimeout(() => { clearTimeout(t); log("y"); }, 40);`,
  `setTimeout(() => { log("a"); setTimeout(log, 0, "c"); }, 20); setTimeout(log, 150, "b");`,
  `let t; setTimeout(() => { clearTimeout(t); log("a"); }, 20); t = setTimeout(log, 60, "b"); setTimeout(log, 100, "c");`,
  `setTimeout(log, -5, "a"); setTimeout(log, "60", "b"); setTimeout(log, NaN, "c"); setTimeout(log, 30, "d");`,
  `clearTimeout(undefined); clearTimeout(12345); clearTimeout("x"); setTimeout(log, 10, "ok");`,
  `setTimeout((a, b) => log(a + b), 10, 1, 2);`,
  `for (let i = 0; i < 5; ++i) setTimeout(log, 50 - i * 10, i);`,
  `setTimeout(() => { setTimeout(log, 30, "inner"); }, 10); setTimeout(log, 100, "outer");`,
  `setTimeout(log, 2 ** 31, "huge"); setTimeout(log, 10, "small");`,
  `const a = setTimeout(log, 30, "a"); setTimeout(log, 30, "b"); setTimeout(() => clearTimeout(a), 10);`,
].map(body => `await new Promise(resolve => { const seen = []; const log = x => seen.push(String(x)); setTimeout(() => resolve(seen.join()), 400); ${body} })`);

const timerAnswers = [];
for (const source of TIMERS) {
  timerAnswers.push(JSON.stringify(await Function(`"use strict"; return (async () => ${source})();`)()));
}
writeFileSync(join(directory, "reference-timers.json"), JSON.stringify({ cases: TIMERS, answers: timerAnswers }) + "\n");
console.log(`timers\t${TIMERS.length} cases`);

for (const [unit, cases] of Object.entries(units)) {
  const answers = cases.map(source => {
    try {
      const value = Function(`"use strict"; return (${source});`)();
      return JSON.stringify(value) ?? "undefined";
    } catch (error) {
      return "throw " + error.name;
    }
  });
  writeFileSync(join(directory, `reference-${unit}.json`), JSON.stringify({ cases, answers }, null, 0) + "\n");
  console.log(`${unit}\t${cases.length} cases`);
}
