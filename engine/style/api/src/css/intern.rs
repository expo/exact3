//! Weak indexes: only returned values own entries; their last drop removes both keys.
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, Weak};

pub struct Table<K: Clone + Eq + Hash + 'static, V: 'static> {
    keys: HashMap<K, Weak<Value<K, V>>>,
    ids: HashMap<usize, Weak<Value<K, V>>>,
    next: usize,
}

impl<K: Clone + Eq + Hash, V> Table<K, V> {
    pub fn new() -> Self {
        Self {
            keys: HashMap::new(),
            ids: HashMap::new(),
            next: 0,
        }
    }

    pub fn intern(table: &'static Mutex<Self>, key: K, value: V) -> Arc<Value<K, V>> {
        let mut t = table.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = t.keys.get(&key).and_then(Weak::upgrade) {
            return value;
        }
        // IDs are never reused: a released raw handle cannot alias a new value.
        t.next = t.next.checked_add(1).expect("calculation handle space");
        assert!(t.next <= usize::MAX >> 3, "calculation handle space");
        let value = Arc::new(Value {
            id: t.next,
            key: key.clone(),
            value,
            table,
        });
        t.keys.insert(key, Arc::downgrade(&value));
        t.ids.insert(value.id, Arc::downgrade(&value));
        value
    }

    pub fn get(&self, id: usize) -> Option<Arc<Value<K, V>>> {
        self.ids.get(&id).and_then(Weak::upgrade)
    }

    #[cfg(test)]
    pub fn contains(&self, key: &K) -> bool {
        self.keys.contains_key(key)
    }
}

pub struct Value<K: Clone + Eq + Hash + 'static, V: 'static> {
    pub id: usize,
    pub key: K,
    pub value: V,
    table: &'static Mutex<Table<K, V>>,
}

impl<K: Clone + Eq + Hash, V> Drop for Value<K, V> {
    fn drop(&mut self) {
        let mut t = self.table.lock().unwrap_or_else(|e| e.into_inner());
        // Another thread may have interned the key after our last owner dropped.
        if t.keys
            .get(&self.key)
            .is_some_and(|v| std::ptr::eq(v.as_ptr(), self))
        {
            t.keys.remove(&self.key);
        }
        t.ids.remove(&self.id);
    }
}
