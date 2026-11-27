//! The view operations whose arguments, callbacks or species constructor can
//! run script that resizes or detaches the buffer. Each re-reads the view
//! after the last point at which script runs, bounds the whole operation
//! against that view and charges it, and only then writes.
use super::*;
use core_builtin::{arg, range};
use exact_js_builtins_core::clamp_index;
use heap::type_error;
use seam::Key;

impl Realm {
    /// ECMA-262 §7.3.22 SpeciesConstructor; `None` names the default.
    pub(crate) fn species_constructor(&mut self, object: V, host: &mut dyn Host) -> Run<Option<V>> {
        let parent = self.get_value(object, Key::Name(b"constructor"), host)?;
        if parent == V::UNDEFINED {
            return Ok(None);
        }
        if !parent.is_object() {
            return Err(type_error());
        }
        self.root(parent)?;
        let key = self.well_known_symbol(b"species")?;
        let species = self.get_value(parent, Key::Word(key), host)?;
        if matches!(species, V::UNDEFINED | V::NULL) {
            return Ok(None);
        }
        self.root(species)?;
        self.require_constructor(species)?;
        Ok(Some(species))
    }

    /// ECMA-262 §23.2.4.1 TypedArraySpeciesCreate (with `species`) or
    /// TypedArrayCreateSameType, through §23.2.4.2: the result is a valid
    /// view of the exemplar's content type, at least as long as a single
    /// length argument asks.
    pub(crate) fn typed_species_create(
        &mut self,
        exemplar: V,
        kind: u8,
        args: &[V],
        species: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        let constructor = if species {
            self.species_constructor(exemplar, host)?
        } else {
            None
        };
        let value = match constructor {
            None => self
                .typed()?
                .call(self, u16::from(kind), V::UNDEFINED, args, host)?,
            Some(constructor) => self.construct(constructor, constructor, args, host)?,
        };
        self.root(value)?;
        let (actual, bytes) = self.view_bytes(value)?;
        let short = matches!(args, [length] if length
            .as_number()
            .is_some_and(|n| (actual.length as f64) < n));
        if bytes.is_none()
            || actual.kind == 1
            || typed::bigint_element_kind(actual.kind) != typed::bigint_element_kind(kind)
            || short
        {
            return Err(type_error());
        }
        Ok(value)
    }

    fn typed_receiver(&self, receiver: V) -> Run<BufferView> {
        let (view, bytes) = self.view_bytes(receiver)?;
        if view.kind == 1 || bytes.is_none() {
            return Err(type_error());
        }
        Ok(view)
    }

    /// The element `value` as a primitive the view's kind stores without
    /// running script: ECMA-262 ToBigInt or ToNumber.
    pub(crate) fn typed_element_value(
        &mut self,
        kind: u8,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if typed::bigint_element_kind(kind) {
            let bits = self.bigint_to_bits64(value, host)?;
            self.bigint_from_bits64(bits, kind == 11)
        } else {
            Ok(V::number(self.to_number(value, host)?))
        }
    }

    fn typed_bound(
        &mut self,
        value: V,
        len: usize,
        default: usize,
        host: &mut dyn Host,
    ) -> Run<usize> {
        if value == V::UNDEFINED {
            return Ok(default);
        }
        Ok(clamp_index(self.to_integer_or_infinity(value, host)?, len))
    }

    /// ECMA-262 §23.2.3.9: the value, start and end convert, then the view is
    /// witnessed once; the clamped span is charged and checked before the
    /// first store.
    pub fn typed_fill(&mut self, receiver: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let view = self.typed_receiver(receiver)?;
        let len = view.length as usize;
        let value = self.typed_element_value(view.kind, arg(args, 0), host)?;
        self.root(value)?;
        let start = self.typed_bound(arg(args, 1), len, 0, host)?;
        let end = self.typed_bound(arg(args, 2), len, len, host)?;
        let now = self.typed_receiver(receiver)?;
        let end = end.min(now.length as usize);
        if start >= end {
            return Ok(receiver);
        }
        let width = self.typed()?.width(now.kind).ok_or_else(type_error)?;
        let count = end - start;
        let first = (now.offset as usize)
            .checked_add(start.checked_mul(width).ok_or_else(range)?)
            .ok_or_else(range)?;
        let span = first..first + count * width;
        for done in (0..count).step_by(4096) {
            self.spend((count - done).min(4096) as u64)?;
        }
        self.writable_buffer(now.buffer)?
            .get(span.clone())
            .ok_or_else(range)?;
        self.typed()?.write(self, receiver, start, value, host)?;
        let bytes = self
            .writable_buffer(now.buffer)?
            .get_mut(span)
            .ok_or_else(range)?;
        let (head, rest) = bytes.split_at_mut(width);
        for element in rest.chunks_exact_mut(width) {
            element.copy_from_slice(head);
        }
        Ok(receiver)
    }

    /// ECMA-262 §23.2.3.27: the species result is created for the requested
    /// count; a nonzero count then witnesses the source again and copies only
    /// what it still holds.
    pub fn typed_slice(&mut self, receiver: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let view = self.typed_receiver(receiver)?;
        let len = view.length as usize;
        let start = self.typed_bound(arg(args, 0), len, 0, host)?;
        let end = self.typed_bound(arg(args, 1), len, len, host)?;
        let count = end.saturating_sub(start);
        let result =
            self.typed_species_create(receiver, view.kind, &[V::number(count as f64)], true, host)?;
        if count == 0 {
            return Ok(result);
        }
        let now = self.typed_receiver(receiver)?;
        let end = end.min(now.length as usize);
        let count = end.saturating_sub(start);
        let provider = self.typed()?;
        let (target, _) = self.view_bytes(result)?;
        if target.kind == now.kind {
            let width = provider.width(now.kind).ok_or_else(type_error)?;
            let bytes = count * width;
            for done in (0..count).step_by(4096) {
                self.spend((count - done).min(4096) as u64)?;
            }
            let from = now.offset as usize + start * width;
            let to = target.offset as usize;
            if now.buffer == target.buffer {
                let data = self.writable_buffer(now.buffer)?;
                if from.max(to) + bytes > data.len() {
                    return Err(range());
                }
                // The clause copies byte by byte in ascending order.
                for i in 0..bytes {
                    data[to + i] = data[from + i];
                }
            } else {
                self.reserve(bytes)?;
                let staged = self
                    .buffer_bytes(now.buffer)?
                    .get(from..from + bytes)
                    .ok_or_else(range)?
                    .to_vec();
                self.writable_buffer(target.buffer)?
                    .get_mut(to..to + bytes)
                    .ok_or_else(range)?
                    .copy_from_slice(&staged);
            }
            return Ok(result);
        }
        for (n, k) in (start..end).enumerate() {
            self.spend(1)?;
            let scope = self.roots.len();
            let value = provider
                .read_value(self, receiver, k)?
                .unwrap_or(V::UNDEFINED);
            self.root(value)?;
            provider.write(self, result, n, value, host)?;
            self.roots.truncate(scope);
        }
        Ok(result)
    }

    /// ECMA-262 §23.2.3.31: the source length is witnessed before the
    /// conversions; the species constructor validates the buffer, offset and
    /// length it is given.
    pub fn typed_subarray(&mut self, receiver: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let (view, _) = self.view_bytes(receiver)?;
        if view.kind == 1 {
            return Err(type_error());
        }
        let width = self.typed()?.width(view.kind).ok_or_else(type_error)?;
        let len = view.length as usize;
        let start = self.typed_bound(arg(args, 0), len, 0, host)?;
        let begin = view.offset as f64 + (start * width) as f64;
        let mut list = vec![view.buffer, V::number(begin)];
        if !(view.tracking && arg(args, 1) == V::UNDEFINED) {
            let end = self.typed_bound(arg(args, 1), len, len, host)?;
            list.push(V::number(end.saturating_sub(start) as f64));
        }
        self.typed_species_create(receiver, view.kind, &list, true, host)
    }

    /// ECMA-262 §23.2.3.26.2 SetTypedArrayFromArrayLike, after the offset's
    /// conversion: the target is witnessed once, then each element is read,
    /// converted and stored in turn, a store past the current view ignored.
    /// `known` is a length the caller has already read.
    pub fn typed_set_array_like(
        &mut self,
        target: V,
        source: V,
        offset: usize,
        known: Option<usize>,
        host: &mut dyn Host,
    ) -> Run<()> {
        let view = self.typed_receiver(target)?;
        let source = self.to_object(source)?;
        self.root(source)?;
        let len = match known {
            Some(len) => len,
            None => self.array_like_length(source, host)?,
        };
        if len
            .checked_add(offset)
            .is_none_or(|end| end > view.length as usize)
        {
            return Err(range());
        }
        let provider = self.typed()?;
        for k in 0..len {
            self.spend(1)?;
            let scope = self.roots.len();
            let value = self.get_value(source, Key::Word(V::number(k as f64)), host)?;
            self.root(value)?;
            provider.write(self, target, offset + k, value, host)?;
            self.roots.truncate(scope);
        }
        Ok(())
    }

    /// ECMA-262 §25.1.6.7 steps 15 to 21: the species constructor's result is
    /// an attached, unshared buffer other than the receiver, at least `len`
    /// bytes long.
    pub fn buffer_species_create(
        &mut self,
        original: V,
        len: usize,
        host: &mut dyn Host,
    ) -> Run<V> {
        let Some(constructor) = self.species_constructor(original, host)? else {
            return self.allocate_buffer(len);
        };
        let result = self.construct(constructor, constructor, &[V::number(len as f64)], host)?;
        self.root(result)?;
        if result.handle_id(K::ArrayBuffer).is_none()
            || result == original
            || self.buffer_bounds(result)?.shared
            || self.buffer_bytes(result)?.len() < len
        {
            return Err(type_error());
        }
        Ok(result)
    }
}
