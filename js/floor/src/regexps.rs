//! Regular expressions: the matcher is the regexp crate's own, reached at
//! its realm-free seam (a program from code units, a match over code units
//! the floor gives, charging the floor's fuel); the protocol around it
//! (`lastIndex`, result arrays, `test`, `match`, `replace`, `split`,
//! `search`) is the floor's. A regexp is a record under the realm's
//! RegExp prototype holding its source, its flags' index into the realm's
//! table of programs, and `lastIndex`.
use crate::heap::*;
use crate::value::*;
use exact_js_regexp::engine::{self, Budget};
use exact_js_vm_api::{Failure, LimitKind};

type Run<T> = Result<T, V>;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

/// The input as code units, and the floor's fuel.
struct Units<'a> {
    units: &'a [u16],
    fuel: &'a mut i64,
}
impl Budget for Units<'_> {
    fn unit(&self, index: usize) -> Option<u16> {
        self.units.get(index).copied()
    }
    fn spend(&mut self, n: usize) -> Result<(), Failure> {
        *self.fuel -= n.div_ceil(4) as i64;
        if *self.fuel < 0 {
            return Err(Failure::Limit(LimitKind::Fuel));
        }
        Ok(())
    }
    fn memory(&mut self, _: usize) -> Result<(), Failure> {
        Ok(())
    }
}

impl Vm {
    pub(crate) unsafe fn failure(&mut self, f: Failure) -> V {
        match f {
            Failure::Thrown(t) => self.type_error(&t.text),
            Failure::Limit(LimitKind::Fuel) => {
                self.status = Status::Fuel;
                HOLE
            }
            Failure::Limit(_) => {
                self.status = Status::Heap;
                HOLE
            }
            Failure::Refused(r) => self.leaves_out(&format!("{}: {}", r.code, r.message)),
        }
    }
    /// A string's code units, the reading charged first.
    pub unsafe fn code_units(&mut self, s: V) -> Run<Vec<u16>> {
        self.visit(*ptr(s).add(1))?;
        Ok(self.units(s))
    }
    pub unsafe fn units(&self, s: V) -> Vec<u16> {
        self.counted(*ptr(s).add(1));
        String::from_utf8_lossy(self.bytes(s))
            .encode_utf16()
            .collect()
    }
    unsafe fn text_of_units(&mut self, units: &[u16]) -> Run<V> {
        let Ok(text) = String::from_utf16(units) else {
            return Err(self.leaves_out("a lone surrogate in a string is left out"));
        };
        self.make_room(4 + text.len() / 8)?;
        Ok(self.new_string(text.as_bytes()))
    }
    unsafe fn field_slot(&mut self, o: V, name: &[u8]) -> Option<*mut V> {
        let atom = self.atom(name);
        if !is_obj(o) {
            return None;
        }
        self.own(o, atom).map(|(s, _, _)| s)
    }
    pub unsafe fn is_regexp(&mut self, v: V) -> bool {
        is_kind(v, K_OBJ) && self.field_slot(v, b"\0regexpProgram").is_some()
    }
    /// A regexp record from source and flags text.
    pub unsafe fn new_regexp(&mut self, source: &[u8], flags: &[u8]) -> Run<V> {
        let key = (source.to_vec(), flags.to_vec());
        let index = match self.regexp_index.get(&key) {
            Some(&i) => i,
            None => {
                let s: Vec<u16> = String::from_utf8_lossy(source).encode_utf16().collect();
                let f: Vec<u16> = String::from_utf8_lossy(flags).encode_utf16().collect();
                let mut fuel = self.fuel;
                let out = engine::program(
                    &s,
                    &f,
                    &mut Units {
                        units: &[],
                        fuel: &mut fuel,
                    },
                );
                self.fuel = fuel;
                let (bits, code) = match out {
                    Ok(p) => p,
                    Err(e) => return Err(self.failure(e)),
                };
                self.regexps.push((bits, code));
                let i = self.regexps.len() - 1;
                self.regexp_index.insert(key, i);
                i
            }
        };
        self.make_room(64)?;
        let proto = self.collection_proto(b"RegExp");
        let shape = self.root_shape(proto, K_OBJ, 4);
        let o = self.new_object(shape);
        self.scratch.push(o);
        let text = self.intern(source);
        let flag_text = self.intern(flags);
        let o = self.scratch.pop().unwrap();
        for (name, v, attrs) in [
            (&b"\0regexpProgram"[..], int(index as i32), A_HIDDEN),
            (b"\0regexpSource", text, A_HIDDEN),
            (b"\0regexpFlags", flag_text, A_HIDDEN),
            (b"lastIndex", int(0), A_HIDDEN | A_FIXED),
        ] {
            let atom = self.atom(name);
            self.add(o, atom, attrs, v);
        }
        Ok(o)
    }
    /// One match of regexp `re` in `input` from its `lastIndex` (global or
    /// sticky) or the start, updating `lastIndex`.
    unsafe fn regexp_find(
        &mut self,
        re: V,
        units: &[u16],
    ) -> Run<Option<(Vec<Option<std::ops::Range<usize>>>, usize)>> {
        let index = as_int(*self.field_slot(re, b"\0regexpProgram").unwrap()) as usize;
        let (flags, code) = (self.regexps[index].0, self.regexps[index].1.clone());
        let global = flags & (engine::GLOBAL | engine::STICKY) != 0;
        let last = *self.field_slot(re, b"lastIndex").unwrap();
        let start = if global {
            let n = self.to_number(last)?;
            if n.is_nan() || n < 0.0 {
                0
            } else {
                n as usize
            }
        } else {
            0
        };
        if start > units.len() {
            if global {
                *self.field_slot(re, b"lastIndex").unwrap() = int(0);
            }
            return Ok(None);
        }
        let mut fuel = self.fuel;
        let found = engine::find(
            &code,
            flags,
            units.len(),
            start,
            &mut Units {
                units,
                fuel: &mut fuel,
            },
        );
        self.fuel = fuel;
        let found = match found {
            Ok(m) => m,
            Err(e) => return Err(self.failure(e)),
        };
        let Some(m) = found.filter(|m| flags & engine::STICKY == 0 || m.whole.start == start)
        else {
            if global {
                *self.field_slot(re, b"lastIndex").unwrap() = int(0);
            }
            return Ok(None);
        };
        if global {
            *self.field_slot(re, b"lastIndex").unwrap() = int(m.whole.end as i32);
        }
        let mut groups = vec![Some(m.whole.clone())];
        groups.extend(m.captures());
        Ok(Some((groups, index)))
    }
    /// The result array of a match: the texts, `index` and `input`.
    unsafe fn match_array(
        &mut self,
        groups: &[Option<std::ops::Range<usize>>],
        units: &[u16],
        input: V,
        program: usize,
    ) -> Run<V> {
        let at = self.scratch.len();
        self.scratch.push(input);
        let mut out = Ok(());
        for g in groups {
            match g {
                Some(r) => match self.text_of_units(&units[r.clone()]) {
                    Ok(v) => self.scratch.push(v),
                    Err(e) => {
                        out = Err(e);
                        break;
                    }
                },
                None => self.scratch.push(UNDEF),
            }
        }
        if let Err(e) = out {
            self.scratch.truncate(at);
            return Err(e);
        }
        let made = self.make_room(32 + groups.len());
        if let Err(e) = made {
            self.scratch.truncate(at);
            return Err(e);
        }
        let items = self.scratch[at + 1..].to_vec();
        let a = self.array_from(&items);
        let input = self.scratch[at];
        self.scratch.truncate(at);
        let index = groups[0].as_ref().map_or(0, |r| r.start);
        let names = engine::names(&self.regexps[program].1);
        let groups_value = if names.iter().any(Option::is_some) {
            return Err(self.leaves_out("named capture groups in a result are left out"));
        } else {
            UNDEF
        };
        for (name, v) in [
            (&b"index"[..], int(index as i32)),
            (b"input", input),
            (b"groups", groups_value),
        ] {
            let atom = self.atom(name);
            self.add(a, atom, 0, v);
        }
        Ok(a)
    }
}

/// `RegExpLiteral` and `new RegExp(pattern, flags)`.
pub unsafe fn literal(vm: &mut Vm, pattern: V, flags: V) -> Run<V> {
    let (p, f) = (vm.bytes(pattern).to_vec(), vm.bytes(flags).to_vec());
    vm.new_regexp(&p, &f)
}
pub unsafe fn construct_regexp(vm: &mut Vm, args: *mut V, argc: usize) -> Run<V> {
    let pattern = arg(args, argc, 0);
    let source = if vm.is_regexp(pattern) {
        let s = *vm.field_slot(pattern, b"\0regexpSource").unwrap();
        vm.bytes(s).to_vec()
    } else if pattern == UNDEF {
        b"(?:)".to_vec()
    } else {
        vm.to_text(pattern)?
    };
    let flags = match arg(args, argc, 1) {
        UNDEF if vm.is_regexp(pattern) => {
            let f = *vm.field_slot(pattern, b"\0regexpFlags").unwrap();
            vm.bytes(f).to_vec()
        }
        UNDEF => vec![],
        f => vm.to_text(f)?,
    };
    vm.new_regexp(&source, &flags)
}
pub unsafe fn regexp_call(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    construct_regexp(vm, args, argc)
}
unsafe fn receiver(vm: &mut Vm, this: V, what: &str) -> Run<()> {
    if vm.is_regexp(this) {
        Ok(())
    } else {
        Err(vm.type_error(&format!("{what} of a value that is not a regexp")))
    }
}
unsafe fn input_text(vm: &mut Vm, v: V) -> Run<V> {
    if is_str(v) && kind_of(ptr(v)) == K_STR {
        return Ok(v);
    }
    let t = vm.to_text(v)?;
    vm.make_room(4 + t.len() / 8)?;
    Ok(vm.new_string(&t))
}
/// `re.exec(s)`.
pub unsafe fn exec(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    receiver(vm, this, "exec")?;
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let s = input_text(vm, arg(args, argc, 0));
    let out = s.and_then(|s| {
        vm.scratch.push(s);
        let units = vm.code_units(s)?;
        let found = vm.regexp_find(vm.scratch[at], &units)?;
        match found {
            None => Ok(NULL),
            Some((groups, program)) => vm.match_array(&groups, &units, vm.scratch[at + 1], program),
        }
    });
    vm.scratch.truncate(at);
    out
}
/// `re.test(s)`.
pub unsafe fn test(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    receiver(vm, this, "test")?;
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let s = input_text(vm, arg(args, argc, 0));
    let out = s.and_then(|s| {
        let units = vm.code_units(s)?;
        Ok(boolean(vm.regexp_find(vm.scratch[at], &units)?.is_some()))
    });
    vm.scratch.truncate(at);
    out
}
/// `s.match(re)`: one match, or every match's text for a global regexp.
pub unsafe fn string_match(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let re = arg(args, argc, 0);
    if !vm.is_regexp(re) {
        return Err(vm.leaves_out("match with a value that is not a regexp is left out"));
    }
    let program = as_int(*vm.field_slot(re, b"\0regexpProgram").unwrap()) as usize;
    if vm.regexps[program].0 & engine::GLOBAL == 0 {
        let at = vm.scratch.len();
        vm.scratch.push(this);
        let from = vm.scratch.as_mut_ptr().add(at);
        let out = exec(vm, re, from, 1);
        vm.scratch.truncate(at);
        return out;
    }
    let at = vm.scratch.len();
    let s = input_text(vm, this)?;
    vm.scratch.extend_from_slice(&[re, s]);
    *vm.field_slot(re, b"lastIndex").unwrap() = int(0);
    let units = vm.code_units(vm.scratch[at + 1])?;
    let mut texts = vec![];
    loop {
        match vm.regexp_find(vm.scratch[at], &units) {
            Ok(Some((g, _))) => {
                let r = g[0].clone().unwrap();
                if r.is_empty() {
                    *vm.field_slot(vm.scratch[at], b"lastIndex").unwrap() = int(r.end as i32 + 1);
                }
                texts.push(r);
            }
            Ok(None) => break,
            Err(e) => {
                vm.scratch.truncate(at);
                return Err(e);
            }
        }
    }
    let base = vm.scratch.len();
    for r in &texts {
        match vm.text_of_units(&units[r.clone()]) {
            Ok(v) => vm.scratch.push(v),
            Err(e) => {
                vm.scratch.truncate(at);
                return Err(e);
            }
        }
    }
    let made = vm.make_room(16 + texts.len());
    let items = vm.scratch[base..].to_vec();
    vm.scratch.truncate(at);
    made?;
    if items.is_empty() {
        return Ok(NULL);
    }
    Ok(vm.array_from(&items))
}
/// `s.search(re)`.
pub unsafe fn search(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let re = arg(args, argc, 0);
    if !vm.is_regexp(re) {
        if is_obj(re) {
            return Err(vm.leaves_out("search with a record that is not a regexp is left out"));
        }
        // A regexp made of the value, as `new RegExp(value)` makes it.
        let at = vm.scratch.len();
        vm.scratch.push(this);
        vm.scratch.push(re);
        let pattern = vm.scratch.as_mut_ptr().add(at + 1);
        let made = construct_regexp(vm, pattern, 1);
        let this = vm.scratch[at];
        vm.scratch.truncate(at);
        let re = made?;
        vm.scratch.push(re);
        let at = vm.scratch.len() - 1;
        let made = vm.scratch.as_mut_ptr().add(at);
        let out = search(vm, this, made, 1);
        vm.scratch.truncate(at);
        return out;
    }
    let program = as_int(*vm.field_slot(re, b"\0regexpProgram").unwrap()) as usize;
    let s = input_text(vm, this)?;
    let units = vm.code_units(s)?;
    let (flags, code) = (
        vm.regexps[program].0 & !(engine::GLOBAL | engine::STICKY),
        vm.regexps[program].1.clone(),
    );
    let mut fuel = vm.fuel;
    let found = engine::find(
        &code,
        flags,
        units.len(),
        0,
        &mut Units {
            units: &units,
            fuel: &mut fuel,
        },
    );
    vm.fuel = fuel;
    match found {
        Ok(Some(m)) => Ok(int(m.whole.start as i32)),
        Ok(None) => Ok(int(-1)),
        Err(e) => Err(vm.failure(e)),
    }
}
/// The replacement text of one match: `$&`, `$1`..`$99`, `` $` ``, `$'`, `$$`.
fn expand(template: &[u16], groups: &[Option<std::ops::Range<usize>>], units: &[u16]) -> Vec<u16> {
    let mut out = vec![];
    let whole = groups[0].clone().unwrap_or(0..0);
    let mut i = 0;
    while i < template.len() {
        let c = template[i];
        if c == b'$' as u16 && i + 1 < template.len() {
            let n = template[i + 1];
            match n {
                0x24 => {
                    out.push(0x24);
                    i += 2;
                    continue;
                }
                0x26 => {
                    out.extend_from_slice(&units[whole.clone()]);
                    i += 2;
                    continue;
                }
                0x60 => {
                    out.extend_from_slice(&units[..whole.start]);
                    i += 2;
                    continue;
                }
                0x27 => {
                    out.extend_from_slice(&units[whole.end..]);
                    i += 2;
                    continue;
                }
                d if (0x30..=0x39).contains(&d) => {
                    let one = (d - 0x30) as usize;
                    let two = template
                        .get(i + 2)
                        .filter(|e| (0x30..=0x39).contains(*e))
                        .map(|e| one * 10 + (*e - 0x30) as usize);
                    let (k, len) = match two {
                        Some(k) if k >= 1 && k < groups.len() => (k, 3),
                        _ => (one, 2),
                    };
                    if k >= 1 && k < groups.len() {
                        if let Some(r) = &groups[k] {
                            out.extend_from_slice(&units[r.clone()]);
                        }
                        i += len;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(c);
        i += 1;
    }
    out
}
/// `s.replace(pattern, replacement)` and `replaceAll`: a string or a
/// regexp pattern; a template or a function replacement.
unsafe fn replace_with(vm: &mut Vm, this: V, args: *mut V, argc: usize, all: bool) -> Run<V> {
    let at = vm.scratch.len();
    let s = input_text(vm, this)?;
    vm.scratch
        .extend_from_slice(&[s, arg(args, argc, 0), arg(args, argc, 1)]);
    let out = replace_rooted(vm, at, all);
    vm.scratch.truncate(at);
    out
}
unsafe fn replace_rooted(vm: &mut Vm, at: usize, all: bool) -> Run<V> {
    let units = vm.code_units(vm.scratch[at])?;
    let pattern = vm.scratch[at + 1];
    let mut matches: Vec<Vec<Option<std::ops::Range<usize>>>> = vec![];
    if vm.is_regexp(pattern) {
        let program = as_int(*vm.field_slot(pattern, b"\0regexpProgram").unwrap()) as usize;
        let global = vm.regexps[program].0 & engine::GLOBAL != 0;
        if all && !global {
            return Err(vm.type_error("replaceAll with a regexp that is not global"));
        }
        if global {
            *vm.field_slot(pattern, b"lastIndex").unwrap() = int(0);
        }
        loop {
            match vm.regexp_find(vm.scratch[at + 1], &units)? {
                Some((g, _)) => {
                    let r = g[0].clone().unwrap();
                    if global && r.is_empty() {
                        *vm.field_slot(vm.scratch[at + 1], b"lastIndex").unwrap() =
                            int(r.end as i32 + 1);
                    }
                    matches.push(g);
                    if !global {
                        break;
                    }
                }
                None => break,
            }
        }
    } else {
        let needle = {
            let t = vm.to_text(pattern)?;
            String::from_utf8_lossy(&t)
                .encode_utf16()
                .collect::<Vec<u16>>()
        };
        let mut from = 0;
        while from <= units.len() {
            let found = (from..=units.len().saturating_sub(needle.len())).find(|&i| {
                i + needle.len() <= units.len() && units[i..i + needle.len()] == needle[..]
            });
            let Some(i) = found else { break };
            matches.push(vec![Some(i..i + needle.len())]);
            if !all {
                break;
            }
            from = i + needle.len().max(1);
        }
    }
    let replacement = vm.scratch[at + 2];
    let function =
        is_obj(replacement) && matches!(kind_of(ptr(replacement)), K_FUN | K_NATIVE | K_BOUND);
    let template = if function {
        vec![]
    } else {
        let t = vm.to_text(replacement)?;
        String::from_utf8_lossy(&t).encode_utf16().collect()
    };
    let mut out = vec![];
    let mut last = 0;
    for g in &matches {
        let whole = g[0].clone().unwrap();
        out.extend_from_slice(&units[last..whole.start]);
        if function {
            let base = vm.scratch.len();
            for r in g {
                match r {
                    Some(r) => {
                        let v = vm.text_of_units(&units[r.clone()])?;
                        vm.scratch.push(v);
                    }
                    None => vm.scratch.push(UNDEF),
                }
            }
            vm.scratch.push(int(whole.start as i32));
            vm.scratch.push(vm.scratch[at]);
            let call_args = vm.scratch[base..].to_vec();
            vm.scratch.truncate(base);
            let r = vm.call(vm.scratch[at + 2], UNDEF, &call_args)?;
            let t = vm.to_text(r)?;
            out.extend(String::from_utf8_lossy(&t).encode_utf16());
        } else {
            out.extend(expand(&template, g, &units));
        }
        last = whole.end;
    }
    out.extend_from_slice(&units[last..]);
    vm.text_of_units(&out)
}
pub unsafe fn replace(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    replace_with(vm, this, args, argc, false)
}
pub unsafe fn replace_all(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    replace_with(vm, this, args, argc, true)
}
/// `s.split(separator, limit)`: by a string or a regexp.
pub unsafe fn split(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let at = vm.scratch.len();
    let s = input_text(vm, this)?;
    vm.scratch.extend_from_slice(&[s, arg(args, argc, 0)]);
    let limit = match arg(args, argc, 1) {
        UNDEF => u32::MAX as usize,
        l => vm.to_number(l)? as u32 as usize,
    };
    let units = vm.code_units(vm.scratch[at])?;
    let sep = vm.scratch[at + 1];
    let mut pieces: Vec<Option<std::ops::Range<usize>>> = vec![];
    if sep == UNDEF {
        pieces.push(Some(0..units.len()));
    } else if vm.is_regexp(sep) {
        let program = as_int(*vm.field_slot(sep, b"\0regexpProgram").unwrap()) as usize;
        let (flags, code) = (
            (vm.regexps[program].0 & !(engine::GLOBAL | engine::STICKY)) | engine::STICKY,
            vm.regexps[program].1.clone(),
        );
        if units.is_empty() {
            let mut fuel = vm.fuel;
            let m = engine::find(
                &code,
                flags,
                0,
                0,
                &mut Units {
                    units: &units,
                    fuel: &mut fuel,
                },
            );
            vm.fuel = fuel;
            if m.map_err(|e| vm.failure(e))?.is_none() {
                pieces.push(Some(0..0));
            }
        } else {
            let (mut p, mut q) = (0, 0);
            while q < units.len() {
                let mut fuel = vm.fuel;
                let m = engine::find(
                    &code,
                    flags,
                    units.len(),
                    q,
                    &mut Units {
                        units: &units,
                        fuel: &mut fuel,
                    },
                );
                vm.fuel = fuel;
                match m.map_err(|e| vm.failure(e))? {
                    Some(m) if m.whole.start == q && m.whole.end != p => {
                        pieces.push(Some(p..q));
                        pieces.extend(m.captures());
                        p = m.whole.end;
                        q = p;
                    }
                    _ => q += 1,
                }
            }
            pieces.push(Some(p..units.len()));
        }
    } else {
        let t = vm.to_text(sep)?;
        let needle: Vec<u16> = String::from_utf8_lossy(&t).encode_utf16().collect();
        if needle.is_empty() {
            for i in 0..units.len() {
                pieces.push(Some(i..i + 1));
            }
        } else {
            let mut p = 0;
            let mut i = 0;
            while i + needle.len() <= units.len() {
                if units[i..i + needle.len()] == needle[..] {
                    pieces.push(Some(p..i));
                    i += needle.len();
                    p = i;
                } else {
                    i += 1;
                }
            }
            pieces.push(Some(p..units.len()));
        }
    }
    pieces.truncate(limit);
    let base = vm.scratch.len();
    for r in &pieces {
        match r {
            Some(r) => {
                let v = vm.text_of_units(&units[r.clone()]);
                match v {
                    Ok(v) => vm.scratch.push(v),
                    Err(e) => {
                        vm.scratch.truncate(at);
                        return Err(e);
                    }
                }
            }
            None => vm.scratch.push(UNDEF),
        }
    }
    let made = vm.make_room(16 + pieces.len());
    let items = vm.scratch[base..].to_vec();
    vm.scratch.truncate(at);
    made?;
    Ok(vm.array_from(&items))
}
/// The accessors of a regexp's prototype, read off the record.
pub unsafe fn regexp_member(vm: &mut Vm, re: V, atom: u32) -> Run<Option<V>> {
    let name = vm.atom_values[atom as usize];
    if !(is_str(name) && kind_of(ptr(name)) == K_STR) {
        return Ok(None);
    }
    let name = vm.bytes(name).to_vec();
    let program = as_int(*vm.field_slot(re, b"\0regexpProgram").unwrap()) as usize;
    let flags = vm.regexps[program].0;
    let bit = match name.as_slice() {
        b"source" => return Ok(Some(*vm.field_slot(re, b"\0regexpSource").unwrap())),
        b"flags" => return Ok(Some(*vm.field_slot(re, b"\0regexpFlags").unwrap())),
        b"global" => engine::GLOBAL,
        b"ignoreCase" => engine::IGNORE_CASE,
        b"multiline" => engine::MULTILINE,
        b"sticky" => engine::STICKY,
        b"unicode" => engine::UNICODE,
        b"dotAll" => engine::DOT_ALL,
        b"hasIndices" => engine::INDICES,
        b"unicodeSets" => engine::UNICODE_SETS,
        _ => return Ok(None),
    };
    Ok(Some(boolean(flags & bit != 0)))
}

macro_rules! flag_getters {
    ($($f:ident, $name:literal;)*) => {$(
        /// A RegExp prototype accessor: the record's flag, `undefined` on
        /// the prototype itself.
        pub unsafe fn $f(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
            let a = vm.atom($name.as_bytes());
            if vm.is_regexp(this) {
                return Ok(regexp_member(vm, this, a)?.unwrap_or(UNDEF));
            }
            if is_obj(this) && this == vm.collection_proto(b"RegExp") {
                return Ok(match $name {
                    "source" => vm.intern(b"(?:)"),
                    "flags" => vm.intern(b""),
                    _ => UNDEF,
                });
            }
            Err(vm.type_error(concat!("get ", $name, " of a value that is not a RegExp")))
        }
    )*};
}
flag_getters! {
    get_source, "source";
    get_flags, "flags";
    get_global, "global";
    get_ignore_case, "ignoreCase";
    get_multiline, "multiline";
    get_sticky, "sticky";
    get_unicode, "unicode";
    get_dot_all, "dotAll";
    get_has_indices, "hasIndices";
    get_unicode_sets, "unicodeSets";
}
