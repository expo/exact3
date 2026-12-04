use super::*;

/// `String.prototype.replace(regexp, replacer)` (also used by `replaceAll`).
pub fn string_replace_regexp(
    vm: &mut Vm,
    this: Value,
    re_val: Value,
    replacer: Value,
    require_global: bool,
) -> Result<Value, Value> {
    let saved = vm.roots.handles.len();
    vm.push_root(Value::UNDEFINED); // placeholder for str_ptr
    vm.push_root(re_val);
    vm.push_root(replacer);
    let str_ptr = ensure_str_ptr(vm, this)?;
    vm.set_root(saved, Value::from_string(str_ptr));

    let re_ptr = vm.root_at(saved + 1).as_ptr().unwrap();
    let compiled = get_compiled(vm, re_ptr);
    let global = (compiled.flags & FLAG_G) != 0;
    if require_global && !global {
        vm.pop_roots(saved);
        return Err(
            vm.make_type_error("String.prototype.replaceAll called with a non-global RegExp")
        );
    }
    let sticky = (compiled.flags & FLAG_Y) != 0;
    let flat = if !global && sticky {
        let start_sv = unsafe { (*(vm.heap.ptr_to_raw(re_ptr) as *const RegExpCell)).last_index };
        let start_pos = to_length(vm, vm.unpack_small_value(start_sv));
        let s_live = vm.root_at(saved).as_ptr().unwrap();
        let m_opt = match exec_compiled_on_str(vm, &compiled, s_live, start_pos) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return finish_regexp_builtin(vm, Err(e));
            }
        };
        let re_live = vm.root_at(saved + 1).as_ptr().unwrap();
        let new_li = m_opt.as_ref().map_or(0, |m| m.end);
        set_regexp_last_index(vm, re_live, Value::from_f64(new_li as f64))
            .map_err(|_| vm.make_range_error("Out of memory"))?;
        let mut caps = Vec::new();
        if let Some(m) = m_opt {
            for cap in m.captures {
                match cap {
                    Some((s, e)) => {
                        caps.push(s);
                        caps.push(e);
                    }
                    None => {
                        caps.push(usize::MAX);
                        caps.push(usize::MAX);
                    }
                }
            }
        }
        FlatMatches {
            num_captures: compiled.num_captures,
            caps,
        }
    } else {
        let s_live = vm.root_at(saved).as_ptr().unwrap();
        match exec_all_flat_on_str(vm, &compiled, s_live, global) {
            Ok(f) => f,
            Err(e) => {
                vm.pop_roots(saved);
                return finish_regexp_builtin(vm, Err(e));
            }
        }
    };
    if global {
        let re_live = vm.root_at(saved + 1).as_ptr().unwrap();
        set_regexp_last_index(vm, re_live, Value::from_f64(0.0))
            .map_err(|_| vm.make_range_error("Out of memory"))?;
    }
    if flat.is_empty() {
        let orig = vm.root_at(saved);
        vm.pop_roots(saved);
        return Ok(orig);
    }

    let repl_is_fn = is_callable(vm, vm.root_at(saved + 2));
    let repl_str = if repl_is_fn {
        String::new()
    } else {
        vm.format_value(vm.root_at(saved + 2))
    };

    // Zero-copy Latin-1 and UTF-16 fast paths (no UTF-8 conversion, no unit_to_byte, no per-match String!)
    if !repl_is_fn && repl_str.is_ascii() {
        let s_live = vm.root_at(saved).as_ptr().unwrap();
        let (is_two_byte, out_buf) = {
            let (raw, tb, _, _) = unsafe { string_parts(vm.heap.cage_base(), s_live) };
            let rbytes = repl_str.as_bytes();
            let n_matches = flat.len();
            if !tb {
                let mut out = Vec::with_capacity(raw.len() + n_matches * rbytes.len());
                let mut last_end = 0usize;
                for mi in 0..n_matches {
                    let (ms, me) = flat.match_span(mi);
                    out.extend_from_slice(&raw[last_end..ms]);
                    expand_replacement_latin1_flat(rbytes, raw, &compiled, &flat, mi, &mut out);
                    last_end = me;
                }
                out.extend_from_slice(&raw[last_end..]);
                (false, out)
            } else {
                let mut out = Vec::with_capacity(raw.len() + n_matches * rbytes.len() * 2);
                let mut last_end = 0usize;
                for mi in 0..n_matches {
                    let (ms, me) = flat.match_span(mi);
                    out.extend_from_slice(&raw[last_end * 2..ms * 2]);
                    expand_replacement_utf16_flat(rbytes, raw, &compiled, &flat, mi, &mut out);
                    last_end = me;
                }
                out.extend_from_slice(&raw[last_end * 2..]);
                (true, out)
            }
        };
        let p = if !is_two_byte {
            vm.alloc_ascii_fast(&out_buf)
        } else {
            vm.alloc_utf16_raw(out_buf)
        }
        .map_err(|_| vm.make_range_error("Out of memory"))?;
        vm.pop_roots(saved);
        return Ok(Value::from_string(p));
    }

    let full_str =
        unsafe { heap_string_to_rust(vm.heap.cage_base(), vm.root_at(saved).as_ptr().unwrap()) };
    let u2b = build_unit_to_byte(&full_str);

    let mut out = String::with_capacity(full_str.len() + 32);
    let mut last_end = 0usize;
    for mi in 0..flat.len() {
        let (ms, me) = flat.match_span(mi);
        out.push_str(&full_str[u2b[last_end]..u2b[ms]]);
        let mut captures = Vec::with_capacity(flat.num_captures);
        for g in 0..flat.num_captures {
            captures.push(flat.capture(mi, g));
        }
        let m = RegExpMatch {
            start: ms,
            end: me,
            captures,
        };
        if repl_is_fn {
            let arg_base = vm.roots.handles.len();
            for cap in &m.captures {
                let s_live = vm.root_at(saved).as_ptr().unwrap();
                let v = match cap {
                    Some((s, e)) => slice_heap_string(vm, s_live, *s, *e)?,
                    None => Value::UNDEFINED,
                };
                vm.push_root(v);
            }
            let mut call_args = Vec::with_capacity(m.captures.len() + 2);
            for ci in 0..m.captures.len() {
                call_args.push(vm.root_at(arg_base + ci));
            }
            call_args.push(Value::from_f64(m.start as f64));
            call_args.push(vm.root_at(saved));
            let cb = vm.root_at(saved + 2);
            let res = vm.call_value(cb, Value::UNDEFINED, &call_args);
            vm.pop_roots(arg_base);
            let res = match res {
                Ok(v) => v,
                Err(e) => {
                    vm.pop_roots(saved);
                    return finish_regexp_builtin(vm, Err(e));
                }
            };
            out.push_str(&vm.format_value(res));
        } else {
            out.push_str(&expand_replacement(
                &repl_str, &full_str, &compiled, &m, &u2b,
            ));
        }
        last_end = me;
    }
    out.push_str(&full_str[u2b[last_end]..]);
    let p = vm
        .alloc_str(&out)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    vm.pop_roots(saved);
    Ok(Value::from_string(p))
}

pub(super) fn expand_replacement_latin1_flat(
    template: &[u8],
    full: &[u8],
    compiled: &CompiledRegExp,
    flat: &FlatMatches,
    mi: usize,
    out: &mut Vec<u8>,
) {
    let (ms, me) = flat.match_span(mi);
    let ncaps = flat.num_captures;
    let mut i = 0;
    while i < template.len() {
        if template[i] != b'$' || i + 1 >= template.len() {
            let start = i;
            i += 1;
            while i < template.len() && template[i] != b'$' {
                i += 1;
            }
            out.extend_from_slice(&template[start..i]);
            continue;
        }
        match template[i + 1] {
            b'$' => {
                out.push(b'$');
                i += 2;
            }
            b'&' => {
                out.extend_from_slice(&full[ms..me]);
                i += 2;
            }
            b'`' => {
                out.extend_from_slice(&full[..ms]);
                i += 2;
            }
            b'\'' => {
                out.extend_from_slice(&full[me..]);
                i += 2;
            }
            b'<' => {
                if !compiled.named_groups.is_empty()
                    && let Some(rel) = template[i + 2..].iter().position(|&b| b == b'>')
                {
                    if let Ok(gname) = core::str::from_utf8(&template[i + 2..i + 2 + rel])
                        && let Some(&(_, gidx)) =
                            compiled.named_groups.iter().find(|(n, _)| n == gname)
                        && let Some((s, e)) = flat.capture(mi, gidx)
                    {
                        out.extend_from_slice(&full[s..e]);
                    }
                    i += 2 + rel + 1;
                } else {
                    out.push(b'$');
                    i += 1;
                }
            }
            b'0'..=b'9' => {
                let d1 = (template[i + 1] - b'0') as usize;
                let (idx, adv) = if i + 2 < template.len() && template[i + 2].is_ascii_digit() {
                    let d2 = d1 * 10 + (template[i + 2] - b'0') as usize;
                    if d2 >= 1 && d2 < ncaps {
                        (d2, 3)
                    } else if d1 >= 1 && d1 < ncaps {
                        (d1, 2)
                    } else {
                        (0, 2)
                    }
                } else if d1 >= 1 && d1 < ncaps {
                    (d1, 2)
                } else {
                    (0, 2)
                };
                if idx > 0 {
                    if let Some((s, e)) = flat.capture(mi, idx) {
                        out.extend_from_slice(&full[s..e]);
                    }
                } else {
                    out.extend_from_slice(&template[i..i + adv]);
                }
                i += adv;
            }
            _ => {
                out.push(b'$');
                i += 1;
            }
        }
    }
}

#[inline]
pub(super) fn push_ascii_as_utf16_le(out: &mut Vec<u8>, bytes: &[u8]) {
    let base = out.len();
    out.reserve(bytes.len() * 2);
    unsafe {
        let dst = out.as_mut_ptr().add(base);
        for (k, &b) in bytes.iter().enumerate() {
            *dst.add(k * 2) = b;
            *dst.add(k * 2 + 1) = 0;
        }
        out.set_len(base + bytes.len() * 2);
    }
}

pub(super) fn expand_replacement_utf16_flat(
    template: &[u8],
    full_le: &[u8],
    compiled: &CompiledRegExp,
    flat: &FlatMatches,
    mi: usize,
    out: &mut Vec<u8>,
) {
    let (ms, me) = flat.match_span(mi);
    let ncaps = flat.num_captures;
    let mut i = 0;
    while i < template.len() {
        if template[i] != b'$' || i + 1 >= template.len() {
            let start = i;
            i += 1;
            while i < template.len() && template[i] != b'$' {
                i += 1;
            }
            push_ascii_as_utf16_le(out, &template[start..i]);
            continue;
        }
        match template[i + 1] {
            b'$' => {
                out.extend_from_slice(&[b'$', 0]);
                i += 2;
            }
            b'&' => {
                out.extend_from_slice(&full_le[ms * 2..me * 2]);
                i += 2;
            }
            b'`' => {
                out.extend_from_slice(&full_le[..ms * 2]);
                i += 2;
            }
            b'\'' => {
                out.extend_from_slice(&full_le[me * 2..]);
                i += 2;
            }
            b'<' => {
                if !compiled.named_groups.is_empty()
                    && let Some(rel) = template[i + 2..].iter().position(|&b| b == b'>')
                {
                    if let Ok(gname) = core::str::from_utf8(&template[i + 2..i + 2 + rel])
                        && let Some(&(_, gidx)) =
                            compiled.named_groups.iter().find(|(n, _)| n == gname)
                        && let Some((s, e)) = flat.capture(mi, gidx)
                    {
                        out.extend_from_slice(&full_le[s * 2..e * 2]);
                    }
                    i += 2 + rel + 1;
                } else {
                    out.extend_from_slice(&[b'$', 0]);
                    i += 1;
                }
            }
            b'0'..=b'9' => {
                let d1 = (template[i + 1] - b'0') as usize;
                let (idx, adv) = if i + 2 < template.len() && template[i + 2].is_ascii_digit() {
                    let d2 = d1 * 10 + (template[i + 2] - b'0') as usize;
                    if d2 >= 1 && d2 < ncaps {
                        (d2, 3)
                    } else if d1 >= 1 && d1 < ncaps {
                        (d1, 2)
                    } else {
                        (0, 2)
                    }
                } else if d1 >= 1 && d1 < ncaps {
                    (d1, 2)
                } else {
                    (0, 2)
                };
                if idx > 0 {
                    if let Some((s, e)) = flat.capture(mi, idx) {
                        out.extend_from_slice(&full_le[s * 2..e * 2]);
                    }
                } else {
                    push_ascii_as_utf16_le(out, &template[i..i + adv]);
                }
                i += adv;
            }
            _ => {
                out.extend_from_slice(&[b'$', 0]);
                i += 1;
            }
        }
    }
}

/// `String.prototype.split(regexp, limit)`
pub fn string_split_regexp(
    vm: &mut Vm,
    this: Value,
    re_val: Value,
    limit_val: Value,
) -> Result<Value, Value> {
    let saved = vm.roots.handles.len();
    vm.push_root(Value::UNDEFINED);
    vm.push_root(re_val);
    vm.push_root(limit_val);
    let str_ptr = ensure_str_ptr(vm, this)?;
    vm.set_root(saved, Value::from_string(str_ptr));
    let limit_live = vm.root_at(saved + 2);

    let limit = if limit_live.is_undefined() {
        u32::MAX as usize
    } else {
        (value_to_number(vm, limit_live) as i64).max(0) as usize
    };
    let arr = alloc_array(vm, 4, ElementsKind::PackedValues)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    let arr_root = vm.push_root(Value::from_object(arr));
    if limit == 0 {
        let out = vm.root_at(arr_root);
        vm.pop_roots(saved);
        return Ok(out);
    }

    let re_ptr = vm.root_at(saved + 1).as_ptr().unwrap();
    let compiled = get_compiled(vm, re_ptr);
    let unicode = (compiled.flags & FLAG_U) != 0;
    let str_len = unsafe {
        string_parts(vm.heap.cage_base(), vm.root_at(saved).as_ptr().unwrap()).2 as usize
    };
    if str_len == 0 {
        let s_live = vm.root_at(saved).as_ptr().unwrap();
        let hit = match exec_compiled_on_str(vm, &compiled, s_live, 0) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return finish_regexp_builtin(vm, Err(e));
            }
        };
        if hit.is_none() {
            let empty_s = vm.root_at(saved);
            array_push(vm, vm.root_at(arr_root).as_ptr().unwrap(), empty_s)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
        }
        let out = vm.root_at(arr_root);
        vm.pop_roots(saved);
        return Ok(out);
    }

    let mut count = 0usize;
    let mut last_end = 0usize;
    let mut pos = 0usize;
    while pos < str_len && count < limit {
        let s_live = vm.root_at(saved).as_ptr().unwrap();
        let Some(m) = (match exec_compiled_on_str(vm, &compiled, s_live, pos) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return finish_regexp_builtin(vm, Err(e));
            }
        }) else {
            break;
        };
        if m.start >= str_len {
            break;
        }
        if m.end == last_end && m.start == m.end {
            pos = advance_str_index(vm, s_live, pos, unicode);
            continue;
        }
        let part = slice_heap_string(vm, vm.root_at(saved).as_ptr().unwrap(), last_end, m.start)?;
        array_push(vm, vm.root_at(arr_root).as_ptr().unwrap(), part)
            .map_err(|_| vm.make_range_error("Out of memory"))?;
        count += 1;
        if count >= limit {
            break;
        }
        for cap in m.captures.iter().skip(1) {
            let v = match cap {
                Some((cs, ce)) => {
                    slice_heap_string(vm, vm.root_at(saved).as_ptr().unwrap(), *cs, *ce)?
                }
                None => Value::UNDEFINED,
            };
            array_push(vm, vm.root_at(arr_root).as_ptr().unwrap(), v)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            count += 1;
            if count >= limit {
                break;
            }
        }
        last_end = m.end;
        pos = if m.start == m.end {
            advance_str_index(vm, vm.root_at(saved).as_ptr().unwrap(), m.end, unicode)
        } else {
            m.end
        };
    }
    if count < limit {
        let tail = slice_heap_string(vm, vm.root_at(saved).as_ptr().unwrap(), last_end, str_len)?;
        array_push(vm, vm.root_at(arr_root).as_ptr().unwrap(), tail)
            .map_err(|_| vm.make_range_error("Out of memory"))?;
    }
    let out = vm.root_at(arr_root);
    vm.pop_roots(saved);
    Ok(out)
}
