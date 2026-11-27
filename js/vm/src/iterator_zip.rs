use super::*;
use descriptors::ENUMERATE;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ZipMode {
    Shortest = 0,
    Longest = 1,
    Strict = 2,
}

impl Realm {
    pub(super) fn iterator_zip(
        &mut self,
        op: Op,
        iterables: V,
        options: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if !iterables.is_object() || options != V::UNDEFINED && !options.is_object() {
            return Err(type_error());
        }
        let mode = if options == V::UNDEFINED {
            V::UNDEFINED
        } else {
            self.get_value(options, Key::Name(b"mode"), host)?
        };
        let mode = if mode == V::UNDEFINED {
            ZipMode::Shortest
        } else {
            self.kind(mode, K::String)?;
            match self.state.heap.bytes(mode)? {
                b"shortest" => ZipMode::Shortest,
                b"longest" => ZipMode::Longest,
                b"strict" => ZipMode::Strict,
                _ => return Err(type_error()),
            }
        };
        let padding = if mode == ZipMode::Longest {
            self.get_value(options, Key::Name(b"padding"), host)?
        } else {
            V::UNDEFINED
        };
        if padding != V::UNDEFINED && !padding.is_object() {
            return Err(type_error());
        }
        self.root(padding)?;
        let inputs = self.record(K::Array, &[], None)?;
        self.root(inputs)?;
        let keyed = op == Op::ZipKeyed;
        if keyed {
            let collected = self.zip_keyed_inputs(inputs, iterables, host);
            self.zip_on_throw(inputs, collected, host)?;
        } else {
            self.zip_inputs(inputs, iterables, host)?;
        }
        let result = self.zip_padding(inputs, padding, keyed, host);
        let pad = self.zip_on_throw(inputs, result, host)?;
        let builtin = V::builtin("Iterator", op.name().as_bytes()).ok_or_else(type_error)?;
        let state = self.record(
            K::Array,
            &[
                inputs,
                builtin,
                V::int(mode as i32),
                V::bool(false),
                V::bool(false),
                pad,
            ],
            None,
        )?;
        self.make_iterator_helper(state)
    }

    fn zip_get_iterable(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        let symbol = self.well_known_symbol(b"iterator")?;
        let method = self.get_value(value, Key::Word(symbol), host)?;
        let iter = self.callback(method, value, &[], host)?;
        self.root(iter)?;
        self.iterator_direct(iter, host)
    }

    fn zip_inputs(&mut self, inputs: V, iterables: V, host: &mut dyn Host) -> Run<()> {
        let outer = self.zip_get_iterable(iterables, host)?;
        self.root(outer)?;
        let scope = self.roots.len();
        loop {
            let next = self.iterator_take(outer, true, host);
            let Some(next) = self.zip_on_throw(inputs, next, host)? else {
                break;
            };
            self.root(next)?;
            let record = self.iterator_flattenable(next, false, host);
            let record = self.zip_on_throw(inputs, record, host);
            let record = self.iterator_abrupt(outer, record, host)?;
            self.append_words(inputs, 0, &[V::UNDEFINED, record])?;
            self.roots.truncate(scope);
        }
        Ok(())
    }

    fn zip_keyed_inputs(&mut self, inputs: V, iterables: V, host: &mut dyn Host) -> Run<()> {
        let keys = self.internal_keys(iterables, true, false, host)?;
        self.root_all(&keys)?;
        let scope = self.roots.len();
        for key in keys {
            self.spend(1)?;
            if self
                .internal_descriptor(iterables, key, host)?
                .is_some_and(|p| p.flags & ENUMERATE != 0)
            {
                let next = self.get_value(iterables, Key::Word(key), host)?;
                if next != V::UNDEFINED {
                    self.root(next)?;
                    let record = self.iterator_flattenable(next, false, host)?;
                    self.append_words(inputs, 0, &[key, record])?;
                }
            }
            self.roots.truncate(scope);
        }
        Ok(())
    }

    fn zip_padding(&mut self, inputs: V, padding: V, keyed: bool, host: &mut dyn Host) -> Run<V> {
        if padding == V::UNDEFINED {
            return Ok(padding);
        }
        let iter = if keyed {
            V::UNDEFINED
        } else {
            self.zip_get_iterable(padding, host)?
        };
        self.root(iter)?;
        let start = self.roots.len();
        for i in (0..self.array_length(inputs)?).step_by(2) {
            let scope = self.roots.len();
            let value = if keyed {
                let key = self.word(inputs, K::Array, i)?;
                self.get_value(padding, Key::Word(key), host)?
            } else {
                self.iterator_next_value(iter, true, host)?
            };
            self.roots.truncate(scope);
            self.root(value)?;
        }
        if !keyed {
            self.close_iterator_record(iter, host)?;
        }
        self.pay_work(self.roots.len() - start)?;
        self.record_roots(K::Array, start, None)
    }

    // Each row visits at most one step per input, including the strict
    // lookahead, and writes one value (and key for zipKeyed) per result field.
    pub(super) fn zip_resume(
        &mut self,
        state: V,
        inputs: V,
        op: Op,
        method: Op,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if inputs == V::UNDEFINED {
            return Ok(None);
        }
        if method == Op::IteratorReturn {
            self.root(inputs)?;
            self.state.heap.set_word(state, 0, V::UNDEFINED)?;
            self.state.heap.set_word(state, 5, V::UNDEFINED)?;
            if self.word(state, K::Array, 3)? == V::bool(false) {
                self.state.heap.set_word(state, 4, V::bool(false))?;
            }
            self.zip_close(inputs, Ok(()), host)?;
            return Ok(None);
        }
        let result = self.zip_next(state, inputs, op == Op::ZipKeyed, host);
        if matches!(result, Ok(None) | Err(Failure::Thrown(_))) {
            self.root(inputs)?;
            self.state.heap.set_word(state, 0, V::UNDEFINED)?;
            self.state.heap.set_word(state, 5, V::UNDEFINED)?;
            return self.zip_close(inputs, result, host);
        }
        result
    }

    fn zip_next(
        &mut self,
        state: V,
        inputs: V,
        keyed: bool,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let mode = self.word(state, K::Array, 2)?;
        let padding = self.word(state, K::Array, 5)?;
        let len = self.array_length(inputs)?;
        let start = self.roots.len();
        if keyed {
            self.root(V::number(shape::DICTIONARY.0 as f64))?;
        }
        let mut values = 0;
        for i in (0..len).step_by(2) {
            let scope = self.roots.len();
            let iter = self.word(inputs, K::Array, i + 1)?;
            self.spend(1)?;
            let value = match self.iterator_take(iter, true, host)? {
                Some(value) => {
                    values += 1;
                    value
                }
                None if mode == V::int(ZipMode::Longest as i32) => {
                    if padding == V::UNDEFINED {
                        V::UNDEFINED
                    } else {
                        self.word(padding, K::Array, i / 2)?
                    }
                }
                None if mode == V::int(ZipMode::Shortest as i32) => {
                    return Ok(None);
                }
                None => {
                    if i != 0 {
                        return Err(type_error());
                    }
                    for j in (3..len).step_by(2) {
                        let iter = self.word(inputs, K::Array, j)?;
                        self.roots.truncate(scope);
                        if self.iterator_take(iter, false, host)?.is_some() {
                            return Err(type_error());
                        }
                    }
                    return Ok(None);
                }
            };
            self.roots.truncate(scope);
            if keyed {
                let key = self.word(inputs, K::Array, i)?;
                self.root_all(&[key, value])?;
            } else {
                self.root(value)?;
            }
        }
        if values == 0 {
            return Ok(None);
        }
        self.pay_work(self.roots.len() - start)?;
        let kind = if keyed { K::Object } else { K::Array };
        let result = self.record_roots(kind, start, None)?;
        if keyed {
            self.root(result)?;
            self.attrs(result)?.prototype = Some(V::NULL);
        }
        self.state.heap.set_word(state, 3, V::bool(true))?;
        Ok(Some(result))
    }

    fn zip_on_throw<T>(&mut self, inputs: V, result: Run<T>, host: &mut dyn Host) -> Run<T> {
        if matches!(result, Err(Failure::Thrown(_))) {
            return self.zip_close(inputs, result, host);
        }
        result
    }

    fn zip_close<T>(&mut self, inputs: V, mut result: Run<T>, host: &mut dyn Host) -> Run<T> {
        let end = self.array_length(inputs)?;
        let scope = self.roots.len();
        for index in (1..end).step_by(2).rev() {
            self.spend(1)?;
            let iter = self.word(inputs, K::Array, index)?;
            if result.is_ok() {
                if let Err(error) = self.close_iterator_record(iter, host) {
                    if !matches!(error, Failure::Thrown(_)) {
                        return Err(error);
                    }
                    result = Err(error);
                }
            } else {
                let pending = self.thrown.take();
                if let Some(value) = pending {
                    self.root(value)?;
                }
                self.close_after_rejection(iter, host)?;
                self.thrown = pending;
            }
            self.roots.truncate(scope);
        }
        result
    }
}
