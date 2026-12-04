//! Per-session Android native-module JNI dispatch seam (LLP 1210.005 D3, P9, P12, P14).
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleCall<'a> {
    pub session_id: u64,
    pub generation: u64,
    pub owner: u64,
    pub request_id: u64,
    pub slice: (&'a str, &'a str),
    pub operation: &'a str,
    pub args_json: &'a str,
}

pub type ModuleDelivery = (u64, u64, Result<String, (String, String)>);

#[derive(Default)]
pub struct ModuleDispatcher {
    session_id: u64,
    pub generation: u64,
    destroyed: bool,
    linked: BTreeSet<(String, String)>,
    pub in_flight: BTreeMap<u64, u64>,
    completed: Vec<ModuleDelivery>,
}

impl ModuleDispatcher {
    pub fn new(session_id: u64, slices: impl IntoIterator<Item = (String, String)>) -> Self {
        Self {
            session_id,
            generation: 1,
            linked: slices.into_iter().collect(),
            ..Self::default()
        }
    }

    pub fn prepare_call(&mut self, call: &ModuleCall<'_>) -> Result<(), String> {
        let (pkg, slice) = call.slice;
        if self.destroyed {
            Err("module dispatcher is destroyed".into())
        } else if (call.session_id, call.generation) != (self.session_id, self.generation) {
            Err("module call session or generation mismatch".into())
        } else if !self.linked.iter().any(|(p, s)| p == pkg && s == slice) {
            Err(format!("unlinked Android module slice {pkg}:{slice}"))
        } else if self.in_flight.insert(call.request_id, call.owner).is_some() {
            Err(format!("duplicate in-flight request {}", call.request_id))
        } else {
            Ok(())
        }
    }

    pub fn deliver_from_jni(&mut self, id: u64, ok: bool, payload: String, err: String) -> bool {
        let Some(owner) = (!self.destroyed)
            .then(|| self.in_flight.remove(&id))
            .flatten()
        else {
            return false;
        };
        let res = if ok { Ok(payload) } else { Err((payload, err)) };
        self.completed.push((id, owner, res));
        true
    }

    pub fn cancel(&mut self, request_id: u64) -> bool {
        self.in_flight.remove(&request_id).is_some()
    }

    pub fn advance_generation(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.in_flight.clear();
    }

    pub fn drain_completions(&mut self) -> Vec<ModuleDelivery> {
        std::mem::take(&mut self.completed)
    }

    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.in_flight.clear();
        self.completed.clear();
    }
}

#[cfg(any(target_os = "android", test))]
pub fn dispatch_to_java(
    env: &mut ::jni::Env<'_>,
    bridge: &::jni::objects::JObject<'_>,
    call: &ModuleCall<'_>,
    ctx: (i32, bool, bool),
) -> ::jni::errors::Result<()> {
    use jni::{jni_sig, jni_str, objects::JValue as V};
    let s = [
        env.new_string(call.slice.0)?,
        env.new_string(call.slice.1)?,
        env.new_string(call.operation)?,
        env.new_string(call.args_json)?,
    ];
    env.call_method(
        bridge,
        jni_str!("dispatchFromNative"),
        jni_sig!(
            "(JJJIZZLjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"
        ),
        &[
            V::Long(call.generation as i64),
            V::Long(call.owner as i64),
            V::Long(call.request_id as i64),
            V::Int(ctx.0),
            V::Bool(ctx.1),
            V::Bool(ctx.2),
            V::Object(&s[0]),
            V::Object(&s[1]),
            V::Object(&s[2]),
            V::Object(&s[3]),
        ],
    )
    .map(drop)
}
