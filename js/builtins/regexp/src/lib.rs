#![forbid(unsafe_code)]

mod fold;
mod matcher;
mod pattern;
mod program;
mod properties;
mod protocol;

use exact_js_vm::{
    BuiltinResult as Result, JsValue as V, Realm, RegExpOperation as Op, RegExpProvider,
};
use exact_js_vm_api::{Failure, Host, LimitKind, Refusal};
use pattern::{
    DOT_ALL, FLAGS, GLOBAL, IGNORE_CASE, INDICES, MULTILINE, STICKY, UNICODE, UNICODE_SETS,
};

/// The engine at its seam with a realm: a pattern's flags and program from
/// code units, and a match over code units a host gives, charging the
/// host's budget. A realm's protocol (lastIndex, result arrays, replace
/// and split) is the host's own.
pub mod engine {
    pub use crate::matcher::{Budget, Match};
    pub use crate::pattern::{
        DOT_ALL, GLOBAL, IGNORE_CASE, INDICES, MULTILINE, STICKY, UNICODE, UNICODE_SETS,
    };
    use exact_js_vm_api::Failure;

    /// The flags and program of `source` under `flags`.
    pub fn program(
        source: &[u16],
        flags: &[u16],
        budget: &mut dyn Budget,
    ) -> Result<(u8, Vec<u8>), Failure> {
        let flags = crate::pattern::flags(flags).map_err(crate::pattern_error)?;
        let tree = crate::pattern::parse(source, flags).map_err(crate::pattern_error)?;
        let code =
            crate::program::compile(tree, flags, Some(&crate::properties::PROPERTIES), budget)?;
        Ok((flags, code))
    }

    /// The first match of `code` at or after `start` in `len` units.
    pub fn find(
        code: &[u8],
        flags: u8,
        len: usize,
        start: usize,
        budget: &mut dyn Budget,
    ) -> Result<Option<Match>, Failure> {
        crate::matcher::find(code, flags, len, start, budget)
    }

    /// The capture group names of a program, in group order.
    pub fn names(code: &[u8]) -> Vec<Option<Vec<u8>>> {
        crate::program::Program::read(code)
            .map(|p| p.names().map(|n| n.map(|(_, b)| b.to_vec())).collect())
            .unwrap_or_default()
    }
}

pub struct RegExp {
    properties: Option<&'static properties::Table>,
}

#[allow(non_upper_case_globals)]
pub static RegExp: RegExp = RegExp { properties: None };
pub static REGEXP_WITH_PROPERTIES: RegExp = RegExp {
    properties: Some(&properties::PROPERTIES),
};

impl RegExpProvider for RegExp {
    fn has_unicode_properties(&self) -> bool {
        self.properties.is_some()
    }

    fn literal(&self, realm: &mut Realm, pattern: V, flags: V) -> Result<V> {
        realm.regexp_scope(|r, base| initialize(r, base, pattern, flags, self.properties))
    }

    fn call(
        &self,
        realm: &mut Realm,
        operation: Op,
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Result<V> {
        realm.regexp_scope(|r, base| {
            r.builtin_spend(args.len() + 1)?;
            if construct && operation != Op::NewRegExp {
                return Err(type_error());
            }
            let arg = args.first().copied().unwrap_or(V::UNDEFINED);
            match operation {
                Op::NewRegExp => constructor(
                    r,
                    base,
                    arg,
                    args.get(1).copied().unwrap_or(V::UNDEFINED),
                    construct,
                    self.properties,
                    host,
                ),
                Op::RegExpExec => builtin_exec(r, base, receiver, arg, host),
                Op::RegExpTest => {
                    if !r.regexp_is_object(receiver) {
                        return Err(type_error());
                    }
                    let input = r.regexp_to_string(arg, host)?;
                    r.builtin_root(input)?;
                    let result = exec(r, base, receiver, input, host)?;
                    Ok(V::bool(result != V::NULL))
                }
                Op::RegExpSource => source(r, receiver),
                Op::RegExpFlags => flags(r, receiver, host),
                Op::RegExpSpecies => Ok(receiver),
                Op::RegExpMatch
                | Op::RegExpMatchAll
                | Op::RegExpReplace
                | Op::RegExpSearch
                | Op::RegExpSplit
                | Op::RegExpStringMatch
                | Op::RegExpStringMatchAll
                | Op::RegExpStringSearch
                | Op::RegExpIteratorNext => {
                    protocol::call(r, base, operation, receiver, args, host)
                }
                Op::ToString => to_string(r, receiver, host),
                _ => {
                    let bit = match operation {
                        Op::RegExpGlobal => GLOBAL,
                        Op::RegExpIgnoreCase => IGNORE_CASE,
                        Op::RegExpMultiline => MULTILINE,
                        Op::RegExpDotAll => DOT_ALL,
                        Op::RegExpUnicode => UNICODE,
                        Op::RegExpUnicodeSets => UNICODE_SETS,
                        Op::RegExpSticky => STICKY,
                        Op::RegExpHasIndices => INDICES,
                        _ => return Err(type_error()),
                    };
                    if let Some((_, flags, _)) = r.regexp_record(receiver)? {
                        Ok(V::bool(flags & bit != 0))
                    } else if r.regexp_global()?.1 == receiver {
                        Ok(V::UNDEFINED)
                    } else {
                        Err(type_error())
                    }
                }
            }
        })
    }

    fn string_protocol(
        &self,
        r: &mut Realm,
        op: Op,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Result<Option<V>> {
        r.regexp_scope(|r, _| protocol::string_method(r, op, receiver, args, host))
    }
}

fn type_error() -> Failure {
    Failure::Thrown("TypeError".into())
}

fn heap() -> Failure {
    Failure::Limit(LimitKind::Heap)
}

/// The capacity charged for a buffer of `len` elements: the next power of
/// two, at least 4. Growth and charges follow it, never `Vec::capacity`,
/// which the standard library promises only to be at least what was asked.
pub(crate) fn requested(len: usize) -> usize {
    if len == 0 {
        0
    } else {
        len.next_power_of_two().max(4)
    }
}

fn pattern_error(e: pattern::Error) -> Failure {
    match e {
        pattern::Error::Syntax(reason) => Failure::Thrown(format!("SyntaxError: {reason}").into()),
        pattern::Error::Unsupported(code) => Failure::Refused(Refusal::new(
            code,
            "use a pattern in the implemented regular expression grammar",
        )),
        pattern::Error::Depth => {
            Failure::Thrown("SyntaxError: a pattern nests at most 128 groups".into())
        }
    }
}

fn is_regexp(r: &mut Realm, value: V, host: &mut dyn Host) -> Result<bool> {
    if !r.regexp_is_object(value) {
        return Ok(false);
    }
    let symbol = r.regexp_get_symbol(value, b"match", host)?;
    if symbol != V::UNDEFINED {
        Ok(r.builtin_truthy(symbol))
    } else {
        Ok(r.regexp_record(value)?.is_some())
    }
}

fn constructor(
    r: &mut Realm,
    base: usize,
    mut source: V,
    mut flags: V,
    construct: bool,
    properties: Option<&'static properties::Table>,
    host: &mut dyn Host,
) -> Result<V> {
    let is_regexp = is_regexp(r, source, host)?;
    if !construct && is_regexp && flags == V::UNDEFINED {
        let constructor = r.regexp_get(source, b"constructor", host)?;
        if constructor == r.regexp_global()?.0 {
            return Ok(source);
        }
    }
    let record = r.regexp_record(source)?;
    if let Some((original, bits, _)) = record {
        source = original;
        r.builtin_root(source)?;
        if flags == V::UNDEFINED {
            let units: Vec<_> = FLAGS
                .iter()
                .filter(|&&(_, bit)| bits & bit != 0)
                .map(|&(c, _)| u16::from(c))
                .collect();
            flags = r.regexp_string(&units)?;
        }
    } else if is_regexp {
        let object = source;
        source = r.regexp_get(object, b"source", host)?;
        r.builtin_root(source)?;
        if flags == V::UNDEFINED {
            flags = r.regexp_get(object, b"flags", host)?;
        }
    } else {
        r.builtin_root(source)?;
    }
    r.builtin_root(flags)?;
    let string = |r: &mut Realm, v, host: &mut dyn Host| {
        if v == V::UNDEFINED {
            r.regexp_string(&[])
        } else {
            r.regexp_to_string(v, host)
        }
    };
    let source = string(r, source, host)?;
    r.builtin_root(source)?;
    let flags = string(r, flags, host)?;
    r.builtin_root(flags)?;
    initialize(r, base, source, flags, properties)
}

fn initialize(
    r: &mut Realm,
    base: usize,
    source: V,
    flag_string: V,
    properties: Option<&properties::Table>,
) -> Result<V> {
    let flag_units = r.regexp_units(flag_string)?;
    let flags_size = flag_units.len().checked_mul(2).ok_or_else(heap)?;
    r.regexp_memory(base.checked_add(flags_size).ok_or_else(heap)?)?;
    let source_units = r.regexp_units(source)?;
    let budget = source_units
        .len()
        .checked_mul(256)
        .and_then(|n| n.checked_add(base))
        .and_then(|n| n.checked_add(flags_size))
        .ok_or_else(heap)?;
    r.regexp_memory(budget)?;
    r.builtin_spend(source_units.len())?;
    let flags = pattern::flags(&flag_units).map_err(pattern_error)?;
    let tree = pattern::parse(&source_units, flags).map_err(pattern_error)?;
    let code = program::compile(
        tree,
        flags,
        properties,
        &mut RealmBudget::new(r, budget, V::UNDEFINED, None),
    )?;
    drop((source_units, flag_units));
    r.regexp_memory(base.checked_add(code.len()).ok_or_else(heap)?)?;
    r.regexp_new(source, flags, code)
}

fn source(r: &mut Realm, receiver: V) -> Result<V> {
    let Some((original, _, _)) = r.regexp_record(receiver)? else {
        if receiver == r.regexp_global()?.1 {
            return r.regexp_string(&[40, 63, 58, 41]);
        }
        return Err(type_error());
    };
    let input = r.regexp_units(original)?;
    if input.is_empty() {
        return r.regexp_string(&[40, 63, 58, 41]);
    }
    let mut output = Vec::new();
    let mut escaped = false;
    let mut class = false;
    for &ch in &input {
        match ch {
            47 if !escaped && !class => output.extend([92, 47]),
            10 | 13 | 0x2028 | 0x2029 => {
                if !escaped {
                    output.push(92);
                }
                match ch {
                    10 => output.push(110),
                    13 => output.push(114),
                    _ => output.extend([117, 50, 48, 50, if ch == 0x2028 { 56 } else { 57 }]),
                }
            }
            _ => output.push(ch),
        }
        if !escaped {
            if ch == 91 {
                class = true;
            }
            if ch == 93 {
                class = false;
            }
        }
        escaped = ch == 92 && !escaped;
    }
    r.regexp_string(&output)
}

fn flags(r: &mut Realm, receiver: V, host: &mut dyn Host) -> Result<V> {
    if !r.regexp_is_object(receiver) {
        return Err(type_error());
    }
    let mut out = Vec::new();
    let properties = [
        b"hasIndices".as_slice(),
        b"global",
        b"ignoreCase",
        b"multiline",
        b"dotAll",
        b"unicode",
        b"unicodeSets",
        b"sticky",
    ];
    for ((ch, _), property) in FLAGS.into_iter().zip(properties) {
        let value = r.regexp_get(receiver, property, host)?;
        if r.builtin_truthy(value) {
            out.push(u16::from(ch));
        }
    }
    r.regexp_string(&out)
}

fn to_string(r: &mut Realm, receiver: V, host: &mut dyn Host) -> Result<V> {
    if !r.regexp_is_object(receiver) {
        return Err(type_error());
    }
    let source = r.regexp_get(receiver, b"source", host)?;
    let source = r.regexp_to_string(source, host)?;
    r.builtin_root(source)?;
    let flags = r.regexp_get(receiver, b"flags", host)?;
    let flags = r.regexp_to_string(flags, host)?;
    r.builtin_root(flags)?;
    let mut units = vec![47];
    units.extend(r.regexp_units(source)?);
    units.push(47);
    units.extend(r.regexp_units(flags)?);
    r.regexp_string(&units)
}

fn exec(r: &mut Realm, base: usize, object: V, input: V, host: &mut dyn Host) -> Result<V> {
    let method = r.regexp_get(object, b"exec", host)?;
    if r.regexp_is_callable(method) {
        let result = r.regexp_call(method, object, &[input], host)?;
        if result == V::NULL || r.regexp_is_object(result) {
            return Ok(result);
        }
        return Err(type_error());
    }
    builtin_exec(r, base, object, input, host)
}

fn length(r: &mut Realm, value: V, host: &mut dyn Host) -> Result<u64> {
    Ok(r.builtin_number(value, host)?
        .max(0.0)
        .trunc()
        .min(9_007_199_254_740_991.) as u64)
}

fn builtin_exec(r: &mut Realm, base: usize, object: V, input: V, host: &mut dyn Host) -> Result<V> {
    let (_, flags, code) = r.regexp_record(object)?.ok_or_else(type_error)?;
    let input = r.regexp_to_string(input, host)?;
    r.builtin_root(input)?;
    let last = r.regexp_get(object, b"lastIndex", host)?;
    let last = length(r, last, host)?;
    let stateful = flags & (GLOBAL | STICKY) != 0;
    let from = if stateful {
        usize::try_from(last).unwrap_or(usize::MAX)
    } else {
        0
    };
    let found = r.with_regexp_ascii(input, |r, len, ascii| {
        let mut budget = RealmBudget::new(r, base, input, ascii);
        matcher::find(&code, flags, len, from, &mut budget)
    })?;
    let Some(found) = found else {
        if stateful {
            r.regexp_set(object, b"lastIndex", V::int(0), host)?;
        }
        return Ok(V::NULL);
    };
    let program = program::Program::read(&code).ok_or_else(type_error)?;
    let scratch = r.regexp_scratch_charge();
    let mut values = Values::new(scratch);
    let spans = || std::iter::once(Some(found.whole.clone())).chain(found.captures());
    for span in spans() {
        let value = if let Some(span) = span {
            r.regexp_slice(input, span.start, span.end)?
        } else {
            V::UNDEFINED
        };
        values.push(r, value)?;
    }
    let groups = named_groups(r, &program, &values.values, host)?;
    r.builtin_root(groups)?;
    let array = values.array(r)?;
    r.builtin_root(array)?;
    r.regexp_memory(scratch)?;
    r.regexp_data(array, b"index", V::number(found.whole.start as f64))?;
    r.regexp_data(array, b"input", input)?;
    r.regexp_data(array, b"groups", groups)?;
    if flags & INDICES != 0 {
        let mut indices = Values::new(scratch);
        for span in spans() {
            let pair = if let Some(span) = span {
                r.builtin_spend(2)?;
                r.regexp_array(&[V::number(span.start as f64), V::number(span.end as f64)])?
            } else {
                V::UNDEFINED
            };
            indices.push(r, pair)?;
        }
        let groups = named_groups(r, &program, &indices.values, host)?;
        r.builtin_root(groups)?;
        let indices = indices.array(r)?;
        r.builtin_root(indices)?;
        r.regexp_data(indices, b"groups", groups)?;
        r.regexp_data(array, b"indices", indices)?;
    }
    if stateful {
        r.regexp_set(
            object,
            b"lastIndex",
            V::number(found.whole.end as f64),
            host,
        )?;
    }
    Ok(array)
}

fn named_groups(
    r: &mut Realm,
    program: &program::Program<'_>,
    values: &[V],
    host: &mut dyn Host,
) -> Result<V> {
    let mut names = program.names().peekable();
    if names.peek().is_none() {
        return Ok(V::UNDEFINED);
    }
    let groups = r.regexp_null_object()?;
    for name in names {
        let (group, label) = name.ok_or_else(type_error)?;
        let value = *values.get(group).ok_or_else(type_error)?;
        r.regexp_scope(|r, base| {
            r.builtin_spend(label.len() / 2 + 1)?;
            r.regexp_memory(base.checked_add(label.len()).ok_or_else(heap)?)?;
            let units: Vec<_> = label
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            let key = r.regexp_string(&units)?;
            r.builtin_root(key)?;
            if value != V::UNDEFINED || r.regexp_get_key(groups, key, host)? == V::UNDEFINED {
                r.regexp_store_key(groups, key, value)?;
            }
            Ok(())
        })?;
    }
    Ok(groups)
}

struct RealmBudget<'a> {
    realm: &'a mut Realm,
    base: usize,
    input: V,
    ascii: Option<&'a [u8]>,
}

impl<'a> RealmBudget<'a> {
    fn new(realm: &'a mut Realm, base: usize, input: V, ascii: Option<&'a [u8]>) -> Self {
        Self {
            realm,
            base,
            input,
            ascii,
        }
    }
}

impl matcher::Budget for RealmBudget<'_> {
    fn unit(&self, index: usize) -> Option<u16> {
        if let Some(ascii) = self.ascii {
            ascii.get(index).copied().map(u16::from)
        } else {
            self.realm.regexp_unit_at(self.input, index)
        }
    }

    fn spend(&mut self, n: usize) -> Result<()> {
        self.realm.builtin_spend(n)
    }

    fn memory(&mut self, bytes: usize) -> Result<()> {
        self.realm
            .regexp_memory(self.base.checked_add(bytes).ok_or_else(heap)?)
    }
}

/// Values kept rooted, charged by their requested length.
struct Values {
    values: Vec<V>,
    base: usize,
}

impl Values {
    fn new(base: usize) -> Self {
        Self {
            values: Vec::new(),
            base,
        }
    }

    fn charge(&self, len: usize) -> Result<usize> {
        let n = requested(len).checked_mul(8).ok_or_else(heap)?;
        self.base.checked_add(n).ok_or_else(heap)
    }

    /// The scratch these values hold: the base and their charge.
    fn held(&self) -> Result<usize> {
        self.charge(self.values.len())
    }

    fn push(&mut self, r: &mut Realm, value: V) -> Result<()> {
        r.builtin_root(value)?;
        let len = self.values.len();
        if requested(len + 1) > requested(len) {
            r.regexp_memory(
                self.charge(len + 1)?
                    .saturating_add(self.charge(len)? - self.base),
            )?;
            self.values
                .try_reserve_exact(requested(len + 1) - len)
                .map_err(|_| heap())?;
            r.regexp_memory(self.charge(len + 1)?)?;
        }
        self.values.push(value);
        Ok(())
    }

    fn array(self, r: &mut Realm) -> Result<V> {
        r.builtin_spend(self.values.len())?;
        r.regexp_array(&self.values)
    }
}
