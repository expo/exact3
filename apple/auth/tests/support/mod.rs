//! A Keychain in memory behind the Security boundary, shared by the store's and the sheet's
//! tests.
#![allow(dead_code)]
use exact_apple_auth::{Item, SecOps, DUPLICATE_ITEM, INTERACTION_NOT_ALLOWED, ITEM_NOT_FOUND};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A Keychain in memory. `fail` answers the next call of the named operation with a status.
/// While `locked`, before first unlock, a record that exists cannot be read and nothing can be
/// written (`errSecInteractionNotAllowed`), but a record that does not exist reads absent, as a
/// real Keychain may answer.
#[derive(Clone, Default)]
pub struct Double {
    pub items: Arc<Mutex<BTreeMap<(String, String), Vec<u8>>>>,
    pub fail: Arc<Mutex<Vec<(&'static str, i32)>>>,
    pub calls: Arc<Mutex<Vec<&'static str>>>,
    pub locked: Arc<AtomicBool>,
}

impl Double {
    pub fn fail(&self, op: &'static str, status: i32) {
        self.fail.lock().unwrap().push((op, status));
    }

    fn call(&self, op: &'static str) -> Result<(), i32> {
        self.calls.lock().unwrap().push(op);
        if op != "copy" && self.locked.load(Ordering::SeqCst) {
            return Err(INTERACTION_NOT_ALLOWED);
        }
        let mut fail = self.fail.lock().unwrap();
        match fail.iter().position(|(name, _)| *name == op) {
            Some(at) => Err(fail.remove(at).1),
            None => Ok(()),
        }
    }

    fn key(item: Item) -> (String, String) {
        (item.service.to_owned(), item.account.to_owned())
    }
}

impl SecOps for Double {
    fn copy(&self, item: Item) -> Result<Vec<u8>, i32> {
        self.call("copy")?;
        let items = self.items.lock().unwrap();
        let found = items.get(&Self::key(item)).ok_or(ITEM_NOT_FOUND)?;
        if self.locked.load(Ordering::SeqCst) {
            return Err(INTERACTION_NOT_ALLOWED);
        }
        Ok(found.clone())
    }

    fn add(&self, item: Item, data: &[u8]) -> Result<(), i32> {
        self.call("add")?;
        let mut items = self.items.lock().unwrap();
        if items.contains_key(&Self::key(item)) {
            return Err(DUPLICATE_ITEM);
        }
        items.insert(Self::key(item), data.to_vec());
        Ok(())
    }

    fn update(&self, item: Item, data: &[u8]) -> Result<(), i32> {
        self.call("update")?;
        let mut items = self.items.lock().unwrap();
        let slot = items.get_mut(&Self::key(item)).ok_or(ITEM_NOT_FOUND)?;
        *slot = data.to_vec();
        Ok(())
    }

    fn delete(&self, item: Item) -> Result<(), i32> {
        self.call("delete")?;
        let mut items = self.items.lock().unwrap();
        items
            .remove(&Self::key(item))
            .map(drop)
            .ok_or(ITEM_NOT_FOUND)
    }
}
