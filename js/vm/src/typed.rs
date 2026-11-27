//! The optional unit owns view arithmetic. The VM owns backing stores,
//! roots, snapshot records, and their admission against the realm budgets.
use super::*;
pub type BuiltinResult<T> = Result<T, Failure>;
#[derive(Clone, Copy)]
pub struct BufferView {
    pub buffer: JsValue,
    pub kind: u8,
    pub offset: u32,
    pub length: u32,
}
#[derive(Clone, Copy)]
pub(super) struct ResolvedView {
    receiver: V,
    epoch: u64,
    view: BufferView,
    backing: u32,
    detached: bool,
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
    pub fn builtin_number(&mut self, v: V, host: &mut dyn Host) -> Run<f64> {
        self.to_number(v, host)
    }
    pub fn buffer_bytes(&self, buf: V) -> Run<&[u8]> {
        self.kind(buf, K::ArrayBuffer)?;
        if self.state.heap.get(buf)?.detached {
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
    pub fn allocate_view(&mut self, v: BufferView) -> Run<V> {
        if !self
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
                V::number(v.length as f64),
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
            let bytes = if cached.detached {
                None
            } else {
                let entry = heap
                    .entry_for(cached.backing, K::ArrayBuffer)
                    .ok_or_else(heap::type_error)?;
                Some(heap.entry_bytes(entry)?)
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
        let view = BufferView {
            buffer,
            kind: word()?.try_into().map_err(|_| heap::type_error())?,
            offset: word()?,
            length: word()?,
        };
        let backing = buffer
            .handle_id(K::ArrayBuffer)
            .ok_or_else(heap::type_error)?;
        let entry = heap
            .entry_for(backing, K::ArrayBuffer)
            .ok_or_else(heap::type_error)?;
        let bytes = heap.entry_bytes(entry)?;
        if !self.typed()?.valid(view, bytes.len(), entry.detached) {
            return Err(heap::type_error());
        }
        self.resolved_view.set(Some(ResolvedView {
            receiver: v,
            epoch,
            view,
            backing,
            detached: entry.detached,
        }));
        Ok((view, (!entry.detached).then_some(bytes)))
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
