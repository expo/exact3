//! Module generation handles shared across worker proxies and in-flight requests.

use std::sync::{Arc, Mutex, OnceLock};

/// One module's identity, shared with its worker proxy.
#[derive(Clone, Default)]
pub struct ModuleIdentity(Arc<Mutex<ModuleInstance>>);

/// One generation of a module. Outstanding work retains it across retirement.
#[derive(Clone, Default, Debug)]
pub struct ModuleInstance(Arc<OnceLock<String>>);

impl ModuleIdentity {
    /// The generation a new call belongs to.
    pub fn instance(&self) -> ModuleInstance {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Fail this generation before dropping its runtime. Later calls belong to a fresh one.
    pub fn retire(&self, message: String) {
        let mut instance = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = instance.0.set(message);
        *instance = ModuleInstance::default();
    }
}

impl PartialEq for ModuleInstance {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ModuleInstance {}

impl ModuleInstance {
    /// Why this generation can no longer execute.
    pub fn failure(&self) -> Option<&str> {
        self.0.get().map(String::as_str)
    }

    /// Strong reference count of the underlying instance handle (used by retirement tests).
    #[doc(hidden)]
    pub fn strong_count(&self) -> usize {
        Arc::strong_count(&self.0)
    }
}
