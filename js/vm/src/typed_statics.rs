use super::*;
use core_builtin::arg;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;

enum Source {
    Indexed(V),
    Collected(usize),
}

impl Realm {
    pub(super) fn typed_static(
        &mut self,
        op: Op,
        ctor: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        if op == Op::TypedArraySpecies {
            return Ok(ctor);
        }
        self.require_constructor(ctor)?;
        if op == Op::Of {
            let result = self.construct_typed_result(ctor, args.len(), host)?;
            for (index, &value) in args.iter().enumerate() {
                self.spend(1)?;
                let scope = self.roots.len();
                self.typed()?.write(self, result, index, value, host)?;
                self.roots.truncate(scope);
            }
            return Ok(result);
        }
        let input = arg(args, 0);
        let map = arg(args, 1);
        if map != V::UNDEFINED && !self.is_callable(map) {
            return Err(type_error());
        }
        let key = self.well_known_symbol(b"iterator")?;
        let method = self.get_value(input, Key::Word(key), host)?;
        let (source, len) = if matches!(method, V::UNDEFINED | V::NULL) {
            let object = self.to_object(input)?;
            self.root(object)?;
            (
                Source::Indexed(object),
                self.array_like_length(object, host)?,
            )
        } else {
            let iterator = self.callback(method, input, &[], host)?;
            self.root(iterator)?;
            let record = self.iterator_direct(iterator, host)?;
            self.root(record)?;
            let first = self.roots.len();
            loop {
                let scope = self.roots.len();
                let value = self.iterator_take(record, true, host)?;
                self.roots.truncate(scope);
                let Some(value) = value else { break };
                self.root(value)?;
            }
            (Source::Collected(first), self.roots.len() - first)
        };
        let result = self.construct_typed_result(ctor, len, host)?;
        // TypedArraySetElement converts each mapped value, then reads the
        // current view. An index lost to script simply receives no write.
        for index in 0..len {
            let scope = self.roots.len();
            self.spend(1)?;
            let value = match source {
                Source::Indexed(object) => self.builtin_indexed_value(object, index, host)?,
                Source::Collected(first) => self.roots[first + index],
            };
            self.root(value)?;
            let value = if map == V::UNDEFINED {
                value
            } else {
                self.callback(map, arg(args, 2), &[value, V::number(index as f64)], host)?
            };
            self.root(value)?;
            self.typed()?.write(self, result, index, value, host)?;
            self.roots.truncate(scope);
        }
        Ok(result)
    }

    fn construct_typed_result(&mut self, ctor: V, len: usize, host: &mut dyn Host) -> Run<V> {
        let result = self.construct(ctor, ctor, &[V::number(len as f64)], host)?;
        self.root(result)?;
        let (view, bytes) = self.view_bytes(result)?;
        if bytes.is_none() || view.kind == 1 || (view.length as usize) < len {
            return Err(type_error());
        }
        Ok(result)
    }

    pub(super) fn typed_array_tag(&mut self, receiver: V) -> Run<V> {
        if receiver.handle_id(K::TypedArray).is_none() {
            return Ok(V::UNDEFINED);
        }
        let id = self.view(receiver)?.kind;
        if id == 1 {
            return Ok(V::UNDEFINED);
        }
        let tag = self
            .typed()?
            .constructor_name(u16::from(id))
            .ok_or_else(type_error)?;
        self.text(tag)
    }
}
