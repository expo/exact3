//! The forms each roster function is called in, over the cells `n`, `m` (numbers), `s`,
//! `u` (strings), `xs` (numbers) and `ws` (strings), and the pools their values are drawn
//! from. Every form is a string, so a result that is not finite is compared as text
//! instead of being refused at the slot it would be written to.

#[derive(Clone, Copy, PartialEq)]
pub enum World {
    Plain,
    /// A router `nav` with a parameterized route.
    Routes,
    /// A router with a share route.
    Shares,
    /// A strings table beside the source.
    Strings,
}

impl World {
    pub fn prelude(self) -> &'static str {
        match self {
            World::Plain | World::Strings => "",
            World::Routes => "routes nav\n  tab home \"/\"\n    post \"/p/:id\"\n\n",
            World::Shares => "routes nav\n  tab home \"/\"\n    share \"/share\"\n  notfound\n\n",
        }
    }
}

pub enum Form {
    /// An expression: a slot's initializer, a derive a text shows and an action's write.
    Show(&'static str),
    /// An expression only an action may evaluate.
    Act(&'static str),
    /// A router an action assigns.
    Verb(&'static str),
}
use Form::{Act, Show, Verb};

pub struct Row {
    pub name: &'static str,
    pub world: World,
    /// The pools `s` and `u` are drawn from; a boot of plain values takes the first two.
    pub s: &'static [&'static str],
    pub u: &'static [&'static str],
    pub forms: &'static [Form],
}

pub const STRINGS: &str = r#"{
  "plain": "No placeholders",
  "greeting": "Hello, {$name}!",
  "count": "{n} items, {n} again; done={done}",
  "pair": "{a}{b}{a}{b}{a}{b}{a}{b}"
}
"#;

pub const NUMBERS_PLAIN: &[&str] = &["3", "2.5", "7", "12", "0.5", "40"];
pub const NUMBERS: &[&str] = &[
    "0",
    "0 * -1",
    "1.5",
    "-1.5",
    "2.5",
    "-2.5",
    "0.5",
    "-0.5",
    "-0.4",
    "1e21",
    "1e-7",
    "123456.789",
    "9007199254740992",
    "-1",
    "1.005",
    "4.35",
    "65536",
    "65537",
    "1e300",
    "0.1",
    "253402300799999",
    "-62135596800000",
    "1700000000000",
    "1081",
    "-1080",
    "86399999",
    "100",
    "2",
    "-3",
    "1",
];
pub const NUMBER_LISTS: &[&str] = &[
    "[3, 1]",
    "[1, 2, 3, 4, 5]",
    "[0.5, -1, 1e21]",
    "[2, 2, 1]",
    "[7]",
    "[1e300, 1e300]",
];
pub const TEXT_LISTS: &[&str] = &[
    "[\"b\", \"a\"]",
    "[\"x\", \"\", \"😀\"]",
    "[\"10\", \"9\", \"1e3\"]",
    "[\"only\"]",
    "[\"ß\", \"Σ\", \"a,b\"]",
];

const TEXT: &[&str] = &[
    "abc",
    "Hello World",
    "",
    " 😀zΣ ",
    "ß",
    "İstanbul",
    "ΟΣ",
    "a,b,,c",
    "\u{feff} x\u{85}\u{a0}",
    "aaa",
    "ǅ",
    "ﬁ",
    "z",
    "ÀÉÎõü",
];
const PART: &[&str] = &["b", ",", "", "a", "😀", " ", "aa", "z", "Σ", "ß", "abc"];
const DATE: &[&str] = &[
    "2024-02-29",
    "2025-02-28",
    "1990-06-15",
    "2026-06-14",
    "2024-13-01",
    "0000-01-01",
    "9999-12-31",
    "2024-1-01",
    "",
    "2025-03-01",
    "2024-01-31",
    "2023-02-29",
    " 2024-01-01",
];
const NUMERAL: &[&str] = &[
    "12",
    " 2.5e2 ",
    "1e400",
    "0x10",
    ".5",
    "5.",
    "-0",
    "+1e-400",
    "1_000",
    "Infinity",
    "12abc",
    "",
    "-.5e-3",
    "1e",
    "٣",
    "0.1e1",
    "00012",
    "\u{feff}7\u{a0}",
    "1e308",
    "1.7976931348623159e308",
    "+",
    ".",
];
const URL: &[&str] = &[
    "/p/2",
    "/",
    "/p/😀",
    "/nope",
    "/p/2?q=1&r=%20#frag",
    "home",
    "/p/a%2Fb",
    "",
    "/p/2#",
    "/p/.",
    "//",
    "/p/3?q=x&q=y",
    "/p/",
    "/share?files=abc&text=hi",
];
const NAME: &[&str] = &["q", "id", "r", "", "home", "files", "text"];
const SEGMENT: &[&str] = &["ok", "a b", "", ".", "..", "a/b", "😀", "%", "é", "a?b#c"];

const fn plain(name: &'static str, forms: &'static [Form]) -> Row {
    Row {
        name,
        world: World::Plain,
        s: TEXT,
        u: PART,
        forms,
    }
}
const fn routed(name: &'static str, forms: &'static [Form]) -> Row {
    Row {
        name,
        world: World::Routes,
        s: URL,
        u: NAME,
        forms,
    }
}

pub const ROSTER: &[Row] = &[
    plain("performanceNow", &[Show("performanceNow().toString()")]),
    plain(
        "formatTime",
        &[
            Show("formatTime(n, m, \"short\")"),
            Show("formatTime(n * 1000, m * 10, \"2-digit\")"),
            Show("formatTime(n / 0, m, \"short\")"),
            Show("formatTime(n, 0 / 0, \"2-digit\")"),
        ],
    ),
    plain(
        "length",
        &[
            Show("s.length.toString()"),
            Show("xs.length.toString()"),
            Show("(s + u).length.toString()"),
        ],
    ),
    plain(
        "isEmpty",
        &[
            Show("s.isEmpty().toString()"),
            Show("xs.filter(x => x > n).isEmpty().toString()"),
            Show("ws.isEmpty().toString()"),
        ],
    ),
    plain(
        "toString",
        &[
            Show("n.toString()"),
            Show("(n / m).toString()"),
            Show("(n * 1e300 * 1e10).toString()"),
            Show("(-(n * m)).toString()"),
            Show("(n > m).toString()"),
            Show("s.toString()"),
        ],
    ),
    plain(
        "floor",
        &[
            Show("floor(n).toString()"),
            Show("floor(n / m).toString()"),
            Show("floor(-(n * 1e300 * 1e10)).toString()"),
        ],
    ),
    plain(
        "max",
        &[
            Show("max(n, m).toString()"),
            Show("max(n / m, m).toString()"),
            Show("(1 / max(n * 0, -(m * 0))).toString()"),
        ],
    ),
    plain(
        "min",
        &[
            Show("min(n, m).toString()"),
            Show("min(n / m, m).toString()"),
            Show("(1 / min(n * 0, -(m * 0))).toString()"),
        ],
    ),
    routed(
        "open",
        &[
            Verb("open(nav, s)"),
            Show("top(open(nav, s)).url"),
            Verb("open(open(nav, s), \"/p/9\")"),
        ],
    ),
    routed(
        "push",
        &[
            Verb("push(nav, s)"),
            Show("top(push(nav, s)).url"),
            Verb("push(push(nav, s), s)"),
        ],
    ),
    routed(
        "replace",
        &[
            Verb("replace(nav, s)"),
            Show("top(replace(nav, s)).name"),
            Verb("replace(push(nav, \"/p/1\"), s)"),
        ],
    ),
    routed(
        "back",
        &[
            Verb("back(nav)"),
            Verb("back(push(push(nav, s), \"/p/1\"))"),
            Show("top(back(push(nav, s))).url"),
        ],
    ),
    routed(
        "select",
        &[
            Verb("select(nav, u)"),
            Verb("select(push(nav, s), \"home\")"),
            Show("top(select(nav, u)).tab"),
        ],
    ),
    routed(
        "go",
        &[
            Verb("go(nav, s)"),
            Show("top(go(nav, s)).url"),
            Verb("go(push(nav, \"/p/1\"), s)"),
        ],
    ),
    routed(
        "stack",
        &[
            Show("stack(nav).length.toString()"),
            Show("stack(push(nav, s)).map(e => e.name).join(\",\")"),
            Show("stack(push(push(nav, s), \"/p/4\")).map(e => e.url).join(\" \")"),
        ],
    ),
    routed(
        "top",
        &[
            Show("top(nav).name"),
            Show("top(push(nav, s)).url"),
            Show("top(push(nav, s)).params.id"),
            Show("top(push(nav, s)).id.toString()"),
        ],
    ),
    routed(
        "depth",
        &[
            Show("depth(nav).toString()"),
            Show("depth(push(nav, s)).toString()"),
            Show("depth(back(push(push(nav, s), \"/p/1\"))).toString()"),
        ],
    ),
    routed(
        "params",
        &[
            Show("params(nav, u).join(\",\")"),
            Show("params(push(nav, s), \"id\").join(\"|\")"),
            Show("params(push(push(nav, s), \"/p/7\"), u).length.toString()"),
        ],
    ),
    routed(
        "searchParam",
        &[
            Show("searchParam(top(nav), \"q\")"),
            Show("searchParam(top(push(nav, s)), \"q\")"),
            Show("searchParam(top(go(nav, s)), \"r\")"),
            Show("searchParam(top(push(nav, s + \"?r=a%2Bb+c&q=\")), \"r\")"),
        ],
    ),
    Row {
        name: "encodeURIComponent",
        world: World::Plain,
        s: SEGMENT,
        u: TEXT,
        forms: &[
            Show("encodeURIComponent(s)"),
            Show("encodeURIComponent(s + u)"),
            Show("encodeURIComponent(u)"),
        ],
    },
    Row {
        name: "encodeRouteSegment",
        world: World::Routes,
        s: SEGMENT,
        u: TEXT,
        forms: &[
            Show("encodeRouteSegment(s)"),
            Show("encodeRouteSegment(s + u)"),
            Show("encodeRouteSegment(u)"),
        ],
    },
    plain(
        "includes",
        &[
            Show("s.includes(u).toString()"),
            Show("xs.includes(n).toString()"),
            Show("ws.includes(u).toString()"),
            Show("(s + u).includes(u).toString()"),
        ],
    ),
    plain(
        "trim",
        &[
            Show("s.trim()"),
            Show("(u + s + u).trim()"),
            Show("(s + \" \").trim().length.toString()"),
        ],
    ),
    plain(
        "first",
        &[
            Show("on(first(xs))"),
            Show("os(first(ws))"),
            Show("on(first(xs.filter(x => x > n)))"),
        ],
    ),
    Row {
        name: "t",
        world: World::Strings,
        s: TEXT,
        u: PART,
        forms: &[
            Show("t(\"plain\")"),
            Show("t(\"greeting\", name=s)"),
            Show("t(\"count\", n=n, done=(n > m))"),
            Show("t(\"pair\", a=s, b=u)"),
        ],
    },
    plain(
        "map",
        &[
            Show("xs.map(x => x * n).join(\",\")"),
            Show("ws.map(w => w + s).join(u)"),
            Show("xs.map(x => x > m).join(\",\")"),
        ],
    ),
    plain(
        "filter",
        &[
            Show("xs.filter(x => x > n).join(\",\")"),
            Show("ws.filter(w => w.includes(u)).join(\",\")"),
            Show("xs.filter(x => x / m > 0).length.toString()"),
        ],
    ),
    plain(
        "join",
        &[
            Show("xs.join(s)"),
            Show("ws.join(u)"),
            Show("[s].join(u)"),
            Show("xs.map(x => x > n).join(u)"),
            Show("xs.map(x => x / m).join(\",\")"),
            Show("range(32767 + xs.length).map(i => \"\").join(\"\").length.toString()"),
        ],
    ),
    Row {
        name: "formatDate",
        world: World::Plain,
        s: DATE,
        u: PART,
        forms: &[
            Show("formatDate(n, m, \"medium\")"),
            Show("formatDate(s, m, \"iso\")"),
            Show("formatDate(n * 86400000, m, \"month-year\")"),
            Show("formatDate(s, 0, \"month-day\")"),
            Show("formatDate(n / 0, m, \"iso\")"),
        ],
    },
    plain(
        "formatNumber",
        &[
            Show("formatNumber(n, \"compact\")"),
            Show("formatNumber(n * m, \"decimal\")"),
            Show("formatNumber(n / m, \"percent\")"),
            Show("formatNumber(n, \"currency\", \"USD\")"),
            Show("formatNumber(n * m, \"currency\", \"JPY\")"),
            Show("formatNumber(n, \"decimal\", 3)"),
        ],
    ),
    plain("frame", &[Act("frame(\"poke\").unavailable.toString()")]),
    plain(
        "measure",
        &[Act("measure(\"poke\").unavailable.toString()")],
    ),
    plain(
        "at",
        &[
            Show("on(xs.at(n))"),
            Show("os(ws.at(m))"),
            Show("on(xs.at(n / m))"),
            Show("on(xs.at(-n))"),
        ],
    ),
    plain(
        "startsWith",
        &[
            Show("s.startsWith(u).toString()"),
            Show("(u + s).startsWith(u).toString()"),
        ],
    ),
    plain(
        "endsWith",
        &[
            Show("s.endsWith(u).toString()"),
            Show("(s + u).endsWith(u).toString()"),
        ],
    ),
    plain(
        "slice",
        &[
            Show("s.slice(n, m)"),
            Show("s.slice(n)"),
            Show("xs.slice(n, m).join(\",\")"),
            Show("ws.slice(m).join(\",\")"),
            Show("(s + u + s).slice(-n, n / m)"),
        ],
    ),
    plain(
        "replaceAll",
        &[
            Show("s.replaceAll(u, \"x\")"),
            Show("s.replaceAll(\"\", u)"),
            Show("(s + u + s).replaceAll(u, s)"),
        ],
    ),
    plain(
        "toLowerCase",
        &[
            Show("s.toLowerCase()"),
            Show("(s + u).toLowerCase()"),
            Show("ws.map(w => w.toLowerCase()).join(\"\")"),
        ],
    ),
    plain(
        "concat",
        &[
            Show("xs.concat([n, m]).join(\",\")"),
            Show("ws.concat([s]).join(u)"),
            Show("xs.concat(xs).length.toString()"),
            // 65,536 steps with one item in `xs`, and over the budget with more.
            Show("range(16384).concat(range(16383 + xs.length)).length.toString()"),
        ],
    ),
    plain(
        "indexOf",
        &[
            Show("s.indexOf(u).toString()"),
            Show("xs.indexOf(n).toString()"),
            Show("ws.indexOf(u).toString()"),
            Show("(s + u).indexOf(u).toString()"),
        ],
    ),
    plain(
        "split",
        &[
            Show("s.split(u).join(\"|\")"),
            Show("s.split(\"\").length.toString()"),
            Show("(s + u + s).split(u).length.toString()"),
        ],
    ),
    plain("elementFromPoint", &[Act("os(elementFromPoint(n, m))")]),
    plain(
        "elementsFromPoint",
        &[Act("elementsFromPoint(n, m).join(\",\")")],
    ),
    plain(
        "querySelectorAll",
        &[Act(
            "querySelectorAll(\"[data-paint~=\\\"accent\\\"]\").join(\",\")",
        )],
    ),
    Row {
        name: "parseNumber",
        world: World::Plain,
        s: NUMERAL,
        u: PART,
        forms: &[
            Show("on(parseNumber(s))"),
            Show("on(parseNumber(s + u))"),
            Show("on(parseNumber(n.toString()))"),
            Show("on(parseNumber((n / m).toString()))"),
        ],
    },
    plain(
        "ceil",
        &[
            Show("ceil(n).toString()"),
            Show("ceil(n / m).toString()"),
            Show("(1 / ceil(-n / 1e9)).toString()"),
        ],
    ),
    plain(
        "round",
        &[
            Show("round(n).toString()"),
            Show("round(n / m).toString()"),
            Show("(1 / round(-n / 1e9)).toString()"),
            Show("round(n + 0.5).toString()"),
        ],
    ),
    Row {
        name: "calendarDiff",
        world: World::Plain,
        s: DATE,
        u: DATE,
        forms: &[
            Show("on(calendarDiff(s, u, \"years\"))"),
            Show("on(calendarDiff(s, u, \"months\"))"),
            Show("on(calendarDiff(u, \"2024-02-29\", \"months\"))"),
        ],
    },
    plain(
        "toFixed",
        &[
            Show("n.toFixed(2)"),
            Show("(n / m).toFixed(0)"),
            Show("(n * m).toFixed(20)"),
            Show("(n / 1000).toFixed(2)"),
            Show("(-n).toFixed(1)"),
        ],
    ),
    plain(
        "formatDecimal",
        &[
            Show("formatDecimal(n, 2)"),
            Show("formatDecimal(round(n * 100), 2)"),
            Show("formatDecimal(n / m, 0)"),
            Show("formatDecimal(n * m, 20)"),
        ],
    ),
    plain(
        "formatDay",
        &[
            Show("formatDay(n, m, 0, \"day\")"),
            Show("formatDay(n, n + m * 86400000, 0, \"day-time\")"),
            Show("formatDay(n, m, m, \"list\")"),
            Show("formatDay(n * 1000, n * 1000 + m, 60, \"section\")"),
        ],
    ),
    plain(
        "sin",
        &[
            Show("sin(n).toString()"),
            Show("sin(n / m).toString()"),
            Show("sin(n * 1e300).toString()"),
        ],
    ),
    plain(
        "cos",
        &[
            Show("cos(n).toString()"),
            Show("cos(n / m).toString()"),
            Show("cos(n * 1e300).toString()"),
        ],
    ),
    plain(
        "sum",
        &[
            Show("sum(xs).toString()"),
            Show("sum(xs.map(x => x / n)).toString()"),
            Show("sum(xs.filter(x => x > m)).toString()"),
            Show("sum(range(32767 + xs.length)).toString()"),
        ],
    ),
    plain(
        "sortBy",
        &[
            Show("sortBy(xs, x => x).join(\",\")"),
            Show("sortBy(ws, w => w.length, \"desc\").join(\",\")"),
            Show("sortBy(xs, x => -x / n, \"asc\").join(\",\")"),
            Show("sortBy(ws, w => w).join(u)"),
        ],
    ),
    plain(
        "toUpperCase",
        &[
            Show("s.toUpperCase()"),
            Show("(s + u).toUpperCase()"),
            Show("ws.map(w => w.toUpperCase()).join(\"\")"),
        ],
    ),
    plain(
        "range",
        &[
            Show("range(n).join(\",\")"),
            Show("range(n / m).length.toString()"),
            Show("range(xs.length).map(i => i * n).join(\" \")"),
            // At the evaluation's budget of 65,536 list steps and one past it.
            Show("range(65536).length.toString()"),
            Show("range(65537).length.toString()"),
        ],
    ),
    plain(
        "flat",
        &[
            Show("[xs, [n]].flat().join(\",\")"),
            Show("[ws, ws].flat().join(u)"),
            Show("xs.map(x => [x, n]).flat().length.toString()"),
            Show("[range(21844), range(xs.length)].flat().length.toString()"),
        ],
    ),
    plain(
        "rangeFrame",
        &[Act("rangeFrame(\"poke\", 0, 1).unavailable.toString()")],
    ),
    Row {
        name: "sharedFiles",
        world: World::Shares,
        s: URL,
        u: NAME,
        forms: &[
            Show("sharedFiles(top(nav), u).files.length.toString()"),
            Show("sharedFiles(top(go(nav, s)), \"files\").pending.toString()"),
        ],
    },
    routed(
        "fragment",
        &[
            Show("fragment(top(nav))"),
            Show("fragment(top(push(nav, s)))"),
            Show("fragment(top(go(nav, s + \"#x%20y\")))"),
        ],
    ),
];
