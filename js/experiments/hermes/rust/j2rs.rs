//! J2 with the columns in Rust memory: Rust owns every column, hands the C
//! shim pointers (no copy), receives rows back into its own vectors, and
//! times and checks each leg. Built with `rustc` alone; see `build.sh`.
//!
//! Usage: j2rs <script.hbc> <j2|wide> <rows> <trials> <scheme: jsi|columns|patch>

use std::ffi::{c_char, c_void, CStr};
use std::sync::Arc;
use std::time::Instant;

#[repr(C)]
struct Field {
    name: *const u8,
    name_len: usize,
    kind: u8,
    children: u32,
}
#[repr(C)]
struct Str {
    bytes: *const u8,
    offsets: *const u32,
    offsets16: *const u32,
    ascii: u8,
}
#[repr(C)]
struct ColsC {
    rows: usize,
    nums: *const *const f64,
    strs: *const Str,
}
#[repr(C)]
struct Sink {
    ctx: *mut c_void,
    numbers: extern "C" fn(*mut c_void, usize, usize) -> *mut f64,
    string: extern "C" fn(*mut c_void, usize, *const u8, usize),
    offsets16: extern "C" fn(*mut c_void, usize, usize) -> *mut u32,
    column: extern "C" fn(*mut c_void, usize, *const u8, usize, *const u32, usize),
}
type Release = extern "C" fn(*mut c_void);
extern "C" {
    fn j2_open(script: *const u8, len: usize, f: *const Field, nf: usize) -> *mut c_void;
    fn j2_close(h: *mut c_void);
    fn j2_error(h: *mut c_void) -> *const c_char;
    fn j2_collect(h: *mut c_void);
    fn j2_prepare_out(h: *mut c_void, json: *const u8, len: usize) -> i32;
    fn j2_check_in(h: *mut c_void, json: *const u8, len: usize) -> i32;
    fn j2_in(h: *mut c_void, scheme: i32, c: *const ColsC, keep: *mut c_void, retain: Release, release: Release) -> i32;
    fn j2_out(h: *mut c_void, scheme: i32, sink: *mut Sink) -> i32;
    fn j2_full(h: *mut c_void, scheme: i32, c: *const ColsC, keep: *mut c_void, retain: Release, release: Release, sink: *mut Sink) -> i32;
}

/// One string column: UTF-8 bytes, byte end offsets and UTF-16 end offsets.
#[derive(Default, PartialEq, Debug)]
struct StrCol {
    bytes: Vec<u8>,
    off: Vec<u32>,
    off16: Vec<u32>,
}
impl StrCol {
    fn push(&mut self, s: &str) {
        if self.off.is_empty() {
            self.off.push(0);
            self.off16.push(0);
        }
        self.bytes.extend_from_slice(s.as_bytes());
        self.off.push(self.bytes.len() as u32);
        let units = s.encode_utf16().count() as u32;
        self.off16.push(self.off16.last().unwrap() + units);
    }
    fn at(&self, i: usize) -> &[u8] {
        &self.bytes[self.off[i] as usize..self.off[i + 1] as usize]
    }
    fn ascii(&self) -> bool {
        self.bytes.is_ascii()
    }
}
#[derive(Default, PartialEq, Debug)]
struct Cols {
    rows: usize,
    num: Vec<Vec<f64>>,
    str: Vec<StrCol>,
}

struct Shape {
    fields: Vec<(String, u8, u32)>, // preorder: name, kind, children
    nnum: usize,
    nstr: usize,
}
fn shape(name: &str) -> Shape {
    let mut f = vec![];
    if name == "j2" {
        for (n, k) in [("id", 0), ("platform", 0), ("minute", 0), ("line", 1), ("station", 1), ("notice", 1)] {
            f.push((n.to_string(), k, 0));
        }
    } else {
        for k in 0..12 {
            f.push((format!("n{k}"), 0, 0));
        }
        for k in 0..8 {
            f.push((format!("s{k}"), 1, 0));
        }
        f.push(("place".into(), 2, 3));
        f.extend([("lat".into(), 0, 0), ("lon".into(), 0, 0), ("name".into(), 1, 0)]);
        f.push(("meta".into(), 2, 2));
        f.extend([("rank".into(), 0, 0), ("tag".into(), 1, 0)]);
    }
    let nnum = f.iter().filter(|x| x.1 == 0).count();
    let nstr = f.iter().filter(|x| x.1 == 1).count();
    Shape { fields: f, nnum, nstr }
}

/// The same rows as the C++ harness's `makeData`.
fn data(name: &str, s: &Shape, n: usize, shift: f64) -> Cols {
    let mut c = Cols { rows: n, num: vec![vec![0.; n]; s.nnum], str: (0..s.nstr).map(|_| StrCol::default()).collect() };
    if name == "j2" {
        let notice = format!("{}Check signs.", "Next stop. ".repeat(14));
        let long = format!("{notice} ");
        for i in 0..n {
            c.num[0][i] = i as f64;
            c.num[1][i] = 2.;
            c.num[2][i] = (i % 60) as f64 + shift;
            c.str[0].push("local");
            c.str[1].push("Central");
            c.str[2].push(if i < 1799 { &long } else { &notice });
        }
        return c;
    }
    for i in 0..n {
        for k in 0..12 {
            c.num[k][i] = (i * (k + 1)) as f64 + k as f64 / 4.0 + if k == 0 { shift } else { 0. };
        }
        for k in 0..8 {
            let mut v = format!("field {k} row {i}");
            if k % 3 == 0 {
                v += " with a longer description that runs on for a while";
            }
            if k == 7 && i % 16 == 0 {
                v += " caf\u{e9}";
            }
            c.str[k].push(&v);
        }
        c.num[12][i] = 51.5 + i as f64 * 1e-4;
        c.num[13][i] = -0.12 - i as f64 * 1e-4;
        c.str[8].push(&format!("Stop {i}"));
        c.num[14][i] = (i % 7) as f64;
        c.str[9].push(&format!("m{}", i % 13));
    }
    c
}

fn json_str(o: &mut String, b: &[u8]) {
    o.push('"');
    for ch in std::str::from_utf8(b).unwrap().chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
}
/// The rows as JSON text, for the script's own rows and for checking.
fn json(s: &Shape, c: &Cols) -> String {
    let mut o = String::from("[");
    for i in 0..c.rows {
        if i > 0 {
            o.push(',');
        }
        let (mut fi, mut ni, mut si) = (0, 0, 0);
        fn rec(o: &mut String, s: &Shape, c: &Cols, i: usize, count: usize, fi: &mut usize, ni: &mut usize, si: &mut usize) {
            o.push('{');
            for k in 0..count {
                let (name, kind, children) = &s.fields[*fi];
                *fi += 1;
                if k > 0 {
                    o.push(',');
                }
                o.push_str(&format!("\"{name}\":"));
                match kind {
                    0 => {
                        o.push_str(&format!("{}", c.num[*ni][i]));
                        *ni += 1;
                    }
                    1 => {
                        json_str(o, c.str[*si].at(i));
                        *si += 1;
                    }
                    _ => rec(o, s, c, i, *children as usize, fi, ni, si),
                }
            }
            o.push('}');
        }
        let top = s.fields.len() - s.fields.iter().filter(|f| f.1 == 2).map(|f| f.2 as usize).sum::<usize>();
        rec(&mut o, s, c, i, top, &mut fi, &mut ni, &mut si);
    }
    o.push(']');
    o
}

// ---- the sink: rows back into Rust's vectors ----

extern "C" fn sink_numbers(ctx: *mut c_void, col: usize, rows: usize) -> *mut f64 {
    let c = unsafe { &mut *(ctx as *mut Cols) };
    c.rows = rows;
    c.num[col] = vec![0.; rows];
    c.num[col].as_mut_ptr()
}
extern "C" fn sink_string(ctx: *mut c_void, col: usize, p: *const u8, n: usize) {
    let c = unsafe { &mut *(ctx as *mut Cols) };
    let s = &mut c.str[col];
    if s.off.is_empty() {
        s.off.push(0);
    }
    s.bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(p, n) });
    s.off.push(s.bytes.len() as u32);
}
extern "C" fn sink_offsets16(ctx: *mut c_void, col: usize, rows: usize) -> *mut u32 {
    let c = unsafe { &mut *(ctx as *mut Cols) };
    c.str[col].off16 = vec![0; rows + 1];
    c.str[col].off16.as_mut_ptr()
}
extern "C" fn sink_column(ctx: *mut c_void, col: usize, b: *const u8, nb: usize, off: *const u32, rows: usize) {
    let c = unsafe { &mut *(ctx as *mut Cols) };
    let s = &mut c.str[col];
    s.bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(b, nb) });
    s.off.extend_from_slice(unsafe { std::slice::from_raw_parts(off, rows + 1) });
}
fn sink(c: &mut Cols) -> Sink {
    Sink { ctx: c as *mut Cols as *mut c_void, numbers: sink_numbers, string: sink_string, offsets16: sink_offsets16, column: sink_column }
}
fn fresh(s: &Shape) -> Cols {
    Cols { rows: 0, num: vec![vec![]; s.nnum], str: (0..s.nstr).map(|_| StrCol::default()).collect() }
}
/// Columns are equal when every row's numbers and strings are.
fn same(a: &Cols, b: &Cols) -> bool {
    a.rows == b.rows
        && a.num == b.num
        && a.str.iter().zip(&b.str).all(|(x, y)| (0..a.rows).all(|i| x.at(i) == y.at(i)))
}

// ---- the engine keeps Rust's columns alive through an Arc ----

extern "C" fn retain(p: *mut c_void) {
    unsafe { Arc::increment_strong_count(p as *const Cols) }
}
extern "C" fn release(p: *mut c_void) {
    unsafe { Arc::decrement_strong_count(p as *const Cols) }
}

fn view(c: &Cols, nums: &mut Vec<*const f64>, strs: &mut Vec<Str>) -> ColsC {
    *nums = c.num.iter().map(|v| v.as_ptr()).collect();
    *strs = c
        .str
        .iter()
        .map(|s| Str { bytes: s.bytes.as_ptr(), offsets: s.off.as_ptr(), offsets16: s.off16.as_ptr(), ascii: s.ascii() as u8 })
        .collect();
    ColsC { rows: c.rows, nums: nums.as_ptr(), strs: strs.as_ptr() }
}

fn ok(h: *mut c_void, status: i32, what: &str) {
    if status != 0 {
        let e = unsafe { CStr::from_ptr(j2_error(h)) }.to_string_lossy();
        panic!("{what}: status {status}: {e}");
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let script = std::fs::read(&a[1]).unwrap();
    let name = a[2].as_str();
    let n: usize = a[3].parse().unwrap();
    let trials: usize = a[4].parse().unwrap();
    let scheme = match a[5].as_str() {
        "jsi" => 0,
        "columns" => 1,
        "patch" => 2,
        other => panic!("unknown scheme {other}"),
    };
    let s = shape(name);
    let input = Arc::new(data(name, &s, n, 0.));
    let expected = data(name, &s, n, 1.);
    let input_json = json(&s, &input);
    let fields: Vec<Field> =
        s.fields.iter().map(|(nm, k, ch)| Field { name: nm.as_ptr(), name_len: nm.len(), kind: *k, children: *ch }).collect();
    let (mut nums, mut strs) = (vec![], vec![]);
    let c = view(&input, &mut nums, &mut strs);
    let keep = Arc::as_ptr(&input) as *mut c_void;
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    for _ in 0..trials {
        let h = unsafe { j2_open(script.as_ptr(), script.len(), fields.as_ptr(), fields.len()) };
        let warm = 10;
        for _ in 0..warm {
            ok(h, unsafe { j2_in(h, scheme, &c, keep, retain, release) }, "in");
        }
        unsafe { j2_collect(h) };
        let t = Instant::now();
        ok(h, unsafe { j2_in(h, scheme, &c, keep, retain, release) }, "in");
        println!("rust-{},{name},{n},in,{:.6}", a[5], ms(t));
        ok(h, unsafe { j2_check_in(h, input_json.as_ptr(), input_json.len()) }, "check in");

        ok(h, unsafe { j2_prepare_out(h, input_json.as_ptr(), input_json.len()) }, "prepare");
        let mut got = fresh(&s);
        for _ in 0..warm {
            got = fresh(&s);
            ok(h, unsafe { j2_out(h, scheme, &mut sink(&mut got)) }, "out");
        }
        assert!(same(&got, &input), "out warm");
        unsafe { j2_collect(h) };
        let mut got = fresh(&s);
        let t = Instant::now();
        ok(h, unsafe { j2_out(h, scheme, &mut sink(&mut got)) }, "out");
        println!("rust-{},{name},{n},out,{:.6}", a[5], ms(t));
        assert!(same(&got, &input), "out");

        for _ in 0..warm {
            let mut got = fresh(&s);
            ok(h, unsafe { j2_full(h, scheme, &c, keep, retain, release, &mut sink(&mut got)) }, "full");
            assert!(same(&got, &expected), "full warm");
        }
        unsafe { j2_collect(h) };
        let mut got = fresh(&s);
        let t = Instant::now();
        ok(h, unsafe { j2_full(h, scheme, &c, keep, retain, release, &mut sink(&mut got)) }, "full");
        println!("rust-{},{name},{n},full,{:.6}", a[5], ms(t));
        assert!(same(&got, &expected), "full");
        unsafe { j2_close(h) };
        // Every buffer the engine held over Rust memory has been released.
        assert_eq!(Arc::strong_count(&input), 1, "the engine still holds Rust's columns");
    }
}
