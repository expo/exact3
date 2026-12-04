//! Unified `engine/core` session co-hosting declared durable origin collections
//! (`store/collection` on Format 2 native / OPFS web) alongside an `ibex3` `app.ts`
//! module speaking `actor_v2` framing and `IBSL` v1 `TypedSlab` row windows
//! (LLP 1210.003 D1, D2).

use exact_collection::{Engine as CollectionEngine, OriginLinks};
use exact_collection_api::origin::{
    Edit, EditDelivery, EditReply, OperationId, OriginHead, OriginPort, Write,
};
use exact_collection_api::{CollectionId, Cut, Descriptor, Value as RecordValue};
use exact_data_actor_api::{
    ActorDoor, ActorError, DecodeBudget, DeliveryVerdict, Envelope, OwnerLife, PassthroughGrant,
    StatelessCall, StatelessReply, WireError, WireMessage, WIRE_VERSION_V2,
};
use exact_js_api::{CallSignature, CompiledModule, JsEngine, RuntimeFault};
use exact_js_value::slab::{encode_rows, SlabLayout, StringOffsetUnit};
use exact_plan::Value;
use exact_store_api::Store;
use std::collections::BTreeMap;

/// Typed refusal returned by `CoreOriginSession`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreOriginError {
    Store(String),
    Actor(String),
    Wire(WireError),
    Js(String),
    Slab(String),
    MissingModule,
    MissingCollection(CollectionId),
}

impl From<WireError> for CoreOriginError {
    fn from(e: WireError) -> Self {
        Self::Wire(e)
    }
}

impl From<ActorError> for CoreOriginError {
    fn from(e: ActorError) -> Self {
        Self::Actor(format!("{e:?}"))
    }
}

impl From<RuntimeFault> for CoreOriginError {
    fn from(e: RuntimeFault) -> Self {
        Self::Js(e.to_string())
    }
}

/// A bounded row window exchanged between the store thread and the `ibex3` module
/// thread as an `IBSL` v1 `TypedSlab` frame wrapped in a v2 wire `Envelope`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginWindowFrame {
    pub collection_id: CollectionId,
    pub head: OriginHead,
    pub row_count: usize,
    pub slab_bytes: Vec<u8>,
}

/// Mounted durable collection partition inside a `CoreOriginSession`.
pub struct MountedCollection<S: Store> {
    pub collection_id: CollectionId,
    pub engine: CollectionEngine<'static, S>,
    pub head: OriginHead,
    next_op_counter: u64,
}

/// Single `engine/core` host-edge session that mounts BOTH declared durable
/// collection partitions AND an `ibex3` module runtime with `actor_v2` door checks.
/// Zero process-wide mutable state (P12).
pub struct CoreOriginSession<S: Store, E: JsEngine> {
    collections: BTreeMap<CollectionId, MountedCollection<S>>,
    engine: Option<E>,
    module: Option<CompiledModule>,
    actor_door: ActorDoor,
    budget: DecodeBudget,
    epoch: u64,
    next_correlation: u64,
}

impl<S: Store, E: JsEngine> CoreOriginSession<S, E> {
    pub fn new(account_partition_id: impl Into<String>, account_partition_epoch: u64) -> Self {
        Self {
            collections: BTreeMap::new(),
            engine: None,
            module: None,
            actor_door: ActorDoor::new(
                account_partition_id,
                account_partition_epoch,
                1,
                DecodeBudget::default(),
            ),
            budget: DecodeBudget::default(),
            epoch: account_partition_epoch,
            next_correlation: 1,
        }
    }

    /// Mount a durable origin collection backed by any `Store` (Format 2 native
    /// `store/file-host`, `store/sqlite`, or OPFS web store).
    pub fn mount_collection(
        &mut self,
        collection_id: CollectionId,
        store: S,
        descriptor: &'static Descriptor<'static>,
        app_id: &'static str,
        name: &'static str,
        links: OriginLinks,
    ) -> Result<OriginHead, CoreOriginError> {
        let mut engine =
            CollectionEngine::new_origin_selected(descriptor, store, app_id, name, links)
                .map_err(|e| CoreOriginError::Store(format!("{e:?}")))?;
        let head = OriginPort::open(&mut engine, app_id, name)
            .map_err(|e| CoreOriginError::Store(format!("{e:?}")))?;
        self.collections.insert(
            collection_id,
            MountedCollection {
                collection_id,
                engine,
                head,
                next_op_counter: 1,
            },
        );
        Ok(head)
    }

    /// Mount an `ibex3` compiled `app.ts` module in the exact same session alongside
    /// any mounted origin collections (unblocking `LLP 1210.003` D1).
    pub fn mount_module(&mut self, engine: E, module: CompiledModule) {
        self.engine = Some(engine);
        self.module = Some(module);
    }

    pub fn actor_door(&self) -> &ActorDoor {
        &self.actor_door
    }

    pub fn actor_door_mut(&mut self) -> &mut ActorDoor {
        &mut self.actor_door
    }

    /// Register a passthrough stream grant for a component/screen owner.
    pub fn open_stream(
        &mut self,
        grant: PassthroughGrant,
        initial_items: usize,
        initial_bytes: usize,
    ) -> Result<(), CoreOriginError> {
        self.actor_door
            .register_stream(grant, initial_items, initial_bytes)?;
        Ok(())
    }

    /// Transition a screen/component stream owner lifecycle (e.g., `OwnerLife::Retired`
    /// atomically cancels in-flight streams on route replace/dismissal).
    pub fn set_owner_life(
        &mut self,
        stream_id: u64,
        life: OwnerLife,
    ) -> Result<(), CoreOriginError> {
        self.actor_door.set_owner_life(stream_id, life)?;
        Ok(())
    }

    /// Commit durable origin writes (`Write::Add`, `Write::Put`, `Write::Set`, `Write::Remove`)
    /// to a mounted collection partition and return the resulting `OriginHead`.
    pub fn edit_collection(
        &mut self,
        collection_id: CollectionId,
        writes: Vec<Write>,
    ) -> Result<OriginHead, CoreOriginError> {
        let mounted = self
            .collections
            .get_mut(&collection_id)
            .ok_or(CoreOriginError::MissingCollection(collection_id))?;
        let op = OperationId {
            epoch: self.epoch,
            counter: mounted.next_op_counter,
        };
        mounted.next_op_counter += 1;
        let edit = Edit {
            collection: collection_id,
            op,
            expected_head: mounted.head,
            writes,
        };
        match mounted.engine.edit(edit) {
            EditDelivery::Answer(EditReply::Committed { head, .. }) => {
                mounted.head = head;
                Ok(head)
            }
            EditDelivery::Answer(EditReply::Refused { why, .. }) => {
                Err(CoreOriginError::Store(format!("refused: {why}")))
            }
            EditDelivery::Reconcile { .. } => Err(CoreOriginError::Store(
                "uncertain commit requires reopen".into(),
            )),
        }
    }

    /// Read a bounded window of rows from a mounted collection and pack them into a
    /// canonical `IBSL` v1 `TypedSlab` frame (`exact-js-value::slab`).
    pub fn read_window_slab(
        &self,
        collection_id: CollectionId,
        limit: usize,
        layout: &SlabLayout,
        unit: StringOffsetUnit,
    ) -> Result<OriginWindowFrame, CoreOriginError> {
        let mounted = self
            .collections
            .get(&collection_id)
            .ok_or(CoreOriginError::MissingCollection(collection_id))?;
        let window = mounted
            .engine
            .read(&Cut::Low, false, limit)
            .map_err(|e| CoreOriginError::Store(format!("{e:?}")))?;
        let mut plan_rows = Vec::with_capacity(window.rows.len());
        for presented in &window.rows {
            let fields: Vec<Value> = presented
                .row
                .fields
                .iter()
                .map(record_to_plan_value)
                .collect();
            plan_rows.push(Value::record(fields));
        }
        let slab_bytes = encode_rows(&plan_rows, layout, unit).map_err(CoreOriginError::Slab)?;
        Ok(OriginWindowFrame {
            collection_id,
            head: window.head,
            row_count: plan_rows.len(),
            slab_bytes,
        })
    }

    /// Admit an `actor_v2` wire-encoded `Envelope` through `ActorDoor` with full
    /// version, epoch, grant, shape, sequence, credit, and decode-budget verification.
    pub fn admit_wire_envelope(
        &mut self,
        wire_bytes: &[u8],
        deliver_active: impl FnOnce(&Envelope) -> Result<(), ActorError>,
    ) -> Result<DeliveryVerdict, CoreOriginError> {
        let env = Envelope::decode(wire_bytes, &self.budget)?;
        let verdict =
            self.actor_door
                .admit_delta(env, |_payload, _budget| Ok(()), deliver_active)?;
        Ok(verdict)
    }

    /// Invoke an exported `app.ts` function through `actor_v2` `StatelessCall`/`StatelessReply`
    /// framing inside the same session that holds the durable origin collection.
    pub fn call_module(
        &mut self,
        export_name: &str,
        args: &[Value],
        signature: Option<&CallSignature>,
    ) -> Result<Value, CoreOriginError> {
        let correlation = self.next_correlation;
        self.next_correlation = self.next_correlation.wrapping_add(1);
        let req_bytes = WireMessage::StatelessCall(StatelessCall {
            correlation,
            grant_id: correlation,
            export_name: export_name.to_owned(),
            args_bytes: Value::list(args.to_vec()).to_bytes(),
        })
        .encode()?;
        let WireMessage::StatelessCall(call) = WireMessage::decode(&req_bytes, &self.budget)?
        else {
            return Err(CoreOriginError::Wire(WireError::UnknownMessage(0)));
        };
        let engine = self.engine.as_mut().ok_or(CoreOriginError::MissingModule)?;
        let module = self.module.as_ref().ok_or(CoreOriginError::MissingModule)?;
        let outcome =
            engine.call_stateless_bytes(module, &call.export_name, &call.args_bytes, signature)?;
        let reply_bytes = WireMessage::StatelessReply(StatelessReply {
            correlation: call.correlation,
            ok: true,
            value_bytes: outcome.value_bytes,
            error_text: String::new(),
        })
        .encode()?;
        let WireMessage::StatelessReply(reply) = WireMessage::decode(&reply_bytes, &self.budget)?
        else {
            return Err(CoreOriginError::Wire(WireError::UnknownMessage(0)));
        };
        Value::from_bytes(&reply.value_bytes)
            .map_err(|e| CoreOriginError::Js(format!("decode return value: {e:?}")))
    }

    /// Construct a wire v2 `Envelope` carrying an `OriginWindowFrame`'s `TypedSlab` bytes.
    pub fn frame_window_envelope(
        &self,
        grant: &PassthroughGrant,
        seq: u64,
        ordering_key: &str,
        frame: &OriginWindowFrame,
    ) -> Result<Vec<u8>, CoreOriginError> {
        let env = Envelope {
            version: WIRE_VERSION_V2,
            correlation: grant.correlation,
            grant_id: grant.grant_id,
            stream_id: grant.stream_id,
            seq,
            account_partition_epoch: grant.account_partition_epoch,
            shape_id: grant.permitted_shape_id,
            ordering_key: ordering_key.to_owned(),
            payload: frame.slab_bytes.clone(),
        };
        Ok(env.encode()?)
    }
}

fn record_to_plan_value(val: &RecordValue) -> Value {
    match val {
        RecordValue::Null => Value::Option(None),
        RecordValue::Boolean(b) => Value::Bool(*b),
        RecordValue::Unsigned(u) => Value::Number(*u as f64),
        RecordValue::Signed(s) => Value::Number(*s as f64),
        RecordValue::Number(n) => Value::Number(*n),
        RecordValue::Text(s) => Value::str(s.as_str()),
        RecordValue::Bytes(_) => Value::Unit,
    }
}
