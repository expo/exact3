//! The optional unit owns view arithmetic. The VM owns backing stores,
//! roots, snapshot records, and their admission against the realm budgets.
use super::*;
pub type BuiltinResult<T> = Result<T, Failure>;
pub const SHARED_BUFFER_ID: u16 = 13;
pub fn bigint_element_kind(kind: u8) -> bool {
    matches!(kind, 11 | 12)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BufferBounds {
    pub max: Option<u32>,
    pub shared: bool,
}

#[derive(Clone, Copy)]
pub struct BufferView {
    pub buffer: JsValue,
    pub kind: u8,
    pub offset: u32,
    pub length: u32,
    pub tracking: bool,
}
#[derive(Clone, Copy)]
pub(super) struct ResolvedView {
    receiver: V,
    epoch: u64,
    view: BufferView,
    backing: u32,
    unavailable: bool,
}
#[derive(Clone, Copy)]
pub struct TypedMember {
    pub id: u16,
    pub name: &'static [u8],
    pub length: i32,
    pub getter: bool,
}
pub trait TypedArrayProvider: Sync {
    fn constructor_name(&self, id: u16) -> Option<&'static [u8]>;
    fn constructor_members(&self, id: u16) -> &'static [TypedMember];
    fn prototype_members(&self, id: u16) -> &'static [TypedMember];
    fn get_f64(
        &self,
        r: &mut Realm,
        view: JsValue,
        index: JsValue,
        host: &mut dyn Host,
    ) -> BuiltinResult<JsValue>;
    fn is_constructor(&self, id: u16) -> bool;
    fn global(&self, name: &[u8]) -> Option<u16>;
    fn property(&self, r: &Realm, receiver: JsValue, name: &[u8])
        -> BuiltinResult<Option<JsValue>>;
    fn call(
        &self,
        r: &mut Realm,
        id: u16,
        receiver: JsValue,
        args: &[JsValue],
        host: &mut dyn Host,
    ) -> BuiltinResult<JsValue>;
    fn read(&self, r: &Realm, view: JsValue, index: usize) -> BuiltinResult<Option<JsValue>>;
    /// The element as a published value; a provider with heap-valued
    /// elements allocates them here. Every provider states it.
    fn read_value(
        &self,
        r: &mut Realm,
        view: JsValue,
        index: usize,
    ) -> BuiltinResult<Option<JsValue>>;
    /// An attached Uint8Array's entire indexed range, if available as bytes.
    fn uint8_elements<'a>(&self, r: &'a Realm, view: JsValue) -> Option<&'a [u8]>;
    fn write(
        &self,
        r: &mut Realm,
        view: JsValue,
        index: usize,
        value: JsValue,
        host: &mut dyn Host,
    ) -> BuiltinResult<()>;
    fn width(&self, kind: u8) -> Option<usize>;
    fn valid(&self, view: BufferView, bytes: usize, detached: bool) -> bool;
}
pub(crate) fn unlinked() -> Refusal {
    Refusal::new("builtin.unlinked", "TypedArrays")
}
impl Realm {
    pub fn with_builtins(
        limits: Limits,
        inputs: SessionInputs,
        provider: &'static dyn TypedArrayProvider,
    ) -> Self {
        let mut r = Self::new(limits, inputs);
        r.state.typed = Some(provider);
        r
    }
    pub(crate) fn typed(&self) -> Run<&'static dyn TypedArrayProvider> {
        self.state.typed.ok_or_else(|| unlinked().into())
    }
    pub fn builtin_spend(&mut self, n: usize) -> Run<()> {
        self.spend(n as u64)
    }
    pub fn builtin_reserve(&mut self, n: usize) -> Run<()> {
        self.reserve(n)
    }
    pub fn builtin_root(&mut self, v: V) -> Run<()> {
        self.root(v)
    }
    pub fn builtin_named_value(&mut self, value: V, name: &[u8], host: &mut dyn Host) -> Run<V> {
        self.get_value(value, seam::Key::Name(name), host)
    }
    pub fn builtin_number(&mut self, v: V, host: &mut dyn Host) -> Run<f64> {
        self.to_number(v, host)
    }
    pub fn buffer_bytes(&self, buf: V) -> Run<&[u8]> {
        self.kind(buf, K::ArrayBuffer)?;
        if self.state.heap.get(buf)?.detached() {
            return Err(heap::type_error());
        }
        self.state.heap.bytes(buf)
    }
    pub fn writable_buffer(&mut self, buf: V) -> Run<&mut [u8]> {
        let cost = self.state.heap.copy_cost(buf)?;
        for start in (0..cost).step_by(4096) {
            self.spend((cost - start).min(4096))?;
        }
        self.state.heap.buffer_mut(buf)
    }
    pub fn allocate_buffer(&mut self, len: usize) -> Run<V> {
        self.ensure(|r| r.state.heap.additional(len, true, None))?;
        self.spend(len as u64)?;
        self.buffer(std::iter::repeat_n(0, len).collect(), false)
    }
    pub fn buffer_bounds(&self, buffer: V) -> Run<BufferBounds> {
        self.kind(buffer, K::ArrayBuffer)?;
        let id = buffer.handle_id(K::ArrayBuffer).unwrap();
        Ok(self.state.heap.bounds.get(&id).copied().unwrap_or_default())
    }

    pub fn allocate_bounded_buffer(&mut self, length: usize, bounds: BufferBounds) -> Run<V> {
        if bounds.max.is_some_and(|max| length > max as usize) {
            return Err(core_builtin::range());
        }
        if bounds == BufferBounds::default() {
            return self.allocate_buffer(length);
        }
        self.ensure(|r| {
            r.state
                .heap
                .additional(length, true, None)
                .saturating_add(32)
        })?;
        let buffer = self.allocate_buffer(length)?;
        self.state
            .heap
            .bounds
            .insert(buffer.handle_id(K::ArrayBuffer).unwrap(), bounds);
        Ok(buffer)
    }

    pub fn resize_buffer(&mut self, buffer: V, size: usize, shared: bool) -> Run<()> {
        let previous = self.buffer_bytes(buffer)?.len();
        let bounds = self.buffer_bounds(buffer)?;
        let max = bounds
            .max
            .filter(|_| bounds.shared == shared)
            .ok_or_else(heap::type_error)?;
        if size > max as usize || shared && size < previous {
            return Err(core_builtin::range());
        }
        if size == previous {
            return Ok(());
        }
        self.ensure_roots(&[], Some(buffer), |r| {
            r.state.heap.additional(size, true, Some(buffer))
        })?;
        self.spend(size as u64)?;
        let keep = size.min(previous);
        let bytes = self.buffer_bytes(buffer)?[..keep]
            .iter()
            .copied()
            .chain(std::iter::repeat_n(0, size - keep))
            .collect();
        self.state
            .heap
            .put(K::ArrayBuffer, heap::Payload::Buffer(bytes), Some(buffer))?;
        Ok(())
    }

    pub fn detach_buffer(&mut self, buffer: V) -> Run<()> {
        self.state.heap.detach(buffer)
    }

    pub fn allocate_view(&mut self, v: BufferView) -> Run<V> {
        if v.tracking && self.buffer_bounds(v.buffer)?.max.is_none()
            || !self
                .typed()?
                .valid(v, self.buffer_bytes(v.buffer)?.len(), false)
        {
            return Err(heap::type_error());
        }
        self.record(
            K::TypedArray,
            &[
                v.buffer,
                V::int(i32::from(v.kind)),
                V::number(v.offset as f64),
                V::number(if v.tracking { u32::MAX } else { v.length } as f64),
            ],
            None,
        )
    }
    pub fn view(&self, v: V) -> Run<BufferView> {
        self.view_bytes(v).map(|(view, _)| view)
    }
    pub fn view_bytes(&self, v: V) -> Run<(BufferView, Option<&[u8]>)> {
        let heap = &self.state.heap;
        let epoch = heap.buffer_epoch;
        // Saturation disables cache hits, including a hit after an epoch wrap.
        if let Some(cached) = self
            .resolved_view
            .get()
            .filter(|cache| epoch != u64::MAX && cache.epoch == epoch && cache.receiver == v)
        {
            let bytes = if cached.unavailable {
                None
            } else {
                heap.entry_for(cached.backing, K::ArrayBuffer)
                    .ok_or_else(heap::type_error)?;
                Some(heap.slice_by_id(cached.backing))
            };
            return Ok((cached.view, bytes));
        }

        self.kind(v, K::TypedArray)?;
        let mut words = heap.words(v)?;
        let buffer = words.next().ok_or_else(heap::type_error)?;
        let mut word = || {
            words
                .next()
                .and_then(Self::index)
                .map(|n| n as u32)
                .ok_or_else(heap::type_error)
        };
        let kind = word()?.try_into().map_err(|_| heap::type_error())?;
        let offset = word()?;
        let length = word()?;
        let mut view = BufferView {
            buffer,
            kind,
            offset,
            length,
            tracking: length == u32::MAX,
        };
        let backing = buffer
            .handle_id(K::ArrayBuffer)
            .ok_or_else(heap::type_error)?;
        let entry = heap
            .entry_for(backing, K::ArrayBuffer)
            .ok_or_else(heap::type_error)?;
        let bytes = heap.slice_by_id(backing);
        let provider = self.typed()?;
        if view.tracking {
            let width = provider.width(view.kind).ok_or_else(heap::type_error)?;
            view.length = bytes
                .len()
                .checked_sub(view.offset as usize)
                .map_or(0, |left| (left / width) as u32);
        }
        let unavailable = entry.detached() || !provider.valid(view, bytes.len(), false);
        if unavailable {
            view.length = 0;
        }
        self.resolved_view.set(Some(ResolvedView {
            receiver: v,
            epoch,
            view,
            backing,
            unavailable,
        }));
        Ok((view, (!unavailable).then_some(bytes)))
    }
    pub fn array_length(&self, v: V) -> Run<usize> {
        self.kind(v, K::Array)?;
        if self.state.heap.get(v)?.elements == ElementKind::Dictionary {
            Self::index(self.word(v, K::Array, 0)?).ok_or_else(heap::type_error)
        } else {
            Ok(self.state.heap.bytes(v)?.len() / 8)
        }
    }
    pub fn array_element(&self, v: V, i: usize) -> Run<V> {
        Ok(self.element(v, i)?.unwrap_or(V::UNDEFINED))
    }
    pub(crate) fn typed_constructor(
        &mut self,
        name: &[u8],
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let provider = self.typed()?;
        provider.call(
            self,
            provider.global(name).ok_or_else(heap::type_error)?,
            V::UNDEFINED,
            args,
            host,
        )
    }
}

impl Realm {
    pub fn builtin_array_like_length(&mut self, value: V, host: &mut dyn Host) -> Run<u64> {
        let object = self.to_object(value)?;
        self.root(object)?;
        self.array_like_length(object, host)
    }

    pub fn builtin_indexed_value(&mut self, value: V, index: u64, host: &mut dyn Host) -> Run<V> {
        self.get_value(value, seam::Key::Word(V::number(index as f64)), host)
    }

    pub fn builtin_typed_array_source(
        &mut self,
        source: V,
        host: &mut dyn Host,
    ) -> Run<(V, usize)> {
        if source.handle_id(K::TypedArray).is_some() {
            let (view, data) = self.view_bytes(source)?;
            if data.is_none() || view.kind == 1 {
                return Err(heap::type_error());
            }
            return Ok((source, view.length as usize));
        }
        let mut iterator = self.iterator(source, true, host)?;
        if let iter::Iter::Indexed { len: Some(len), .. } = iterator {
            // A length past every view's limit is refused on every target.
            let len = u32::try_from(len).map_err(|_| core_builtin::range())?;
            return Ok((source, len as usize));
        }
        let start = self.roots.len();
        loop {
            let scratch = self.roots.len();
            let item = self.next_value(&mut iterator, host)?;
            self.roots.truncate(scratch);
            let Some(item) = item else { break };
            self.root(item)?;
        }
        let length = self.roots.len() - start;
        self.record_roots(K::Array, start, None)
            .map(|array| (array, length))
    }
}
