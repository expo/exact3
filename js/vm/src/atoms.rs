//! Property names interned once.
//!
//! Each name node of the shape table carries its name's atom, and two names
//! of at most `LONGEST` bytes are equal exactly when their atoms are; a
//! longer name has no atom and is compared by its bytes. The table holds the names of the
//! live name nodes and nothing else, each by the node's own allocation, with
//! the number of nodes naming it: a name leaves when its last node is
//! retired. So it is bounded by the shape table's cap, and the node charge
//! (96 bytes and the name) covers it, since the transitions it keys hold two
//! words a node where they held a name. It is rebuilt with the nodes when an
//! image is decoded and is never written to one; an atom's number is never
//! observable.
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    sync::Arc,
};

/// A fixed, unseeded hash, so a table's layout is the same on every run.
#[derive(Clone, Copy, Default)]
pub(crate) struct NameHasher(u64);

impl NameHasher {
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for NameHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        let (words, tail) = bytes.as_chunks::<8>();
        for word in words {
            self.mix(u64::from_le_bytes(*word));
        }
        let last = match *tail {
            [] => 0,
            [a] => u64::from(a),
            [a, b] => u64::from(u16::from_le_bytes([a, b])),
            [a, b, c] => u64::from(u32::from_le_bytes([a, b, c, 0])),
            [a, b, c, d] => u64::from(u32::from_le_bytes([a, b, c, d])),
            [a, b, c, d, e] => u64::from_le_bytes([a, b, c, d, e, 0, 0, 0]),
            [a, b, c, d, e, f] => u64::from_le_bytes([a, b, c, d, e, f, 0, 0]),
            [a, b, c, d, e, f, g] => u64::from_le_bytes([a, b, c, d, e, f, g, 0]),
            _ => unreachable!(),
        };
        self.mix(last ^ ((tail.len() as u64) << 56));
    }
    fn write_u32(&mut self, n: u32) {
        self.mix(u64::from(n));
    }
    fn write_u64(&mut self, n: u64) {
        self.mix(n);
    }
    fn write_usize(&mut self, n: usize) {
        self.mix(n as u64);
    }
}

pub(crate) type Map<K, V> = HashMap<K, V, BuildHasherDefault<NameHasher>>;

/// The atom of a node keyed by a symbol or by a name longer than `LONGEST`,
/// or retired.
pub(crate) const NO_ATOM: u32 = u32::MAX;
/// The longest name interned. A longer one is compared by its bytes as a
/// walk pays for them, so finding an atom never hashes more than this for
/// one lookup (`1189/fuel`).
pub(crate) const LONGEST: usize = 256;

#[derive(Clone, Default)]
pub(crate) struct Atoms {
    ids: Map<Arc<[u8]>, u32>,
    /// By atom, the live nodes naming it; zero for a free atom.
    nodes: Vec<u32>,
    free: Vec<u32>,
    /// Development only: the bytes of the names looked up, each hashed whole.
    #[cfg(debug_assertions)]
    pub(crate) hashed: std::cell::Cell<u64>,
}

impl Atoms {
    /// The atom of `name`, if a live node names it.
    #[inline]
    pub(crate) fn get(&self, name: &[u8]) -> Option<u32> {
        if name.len() > LONGEST {
            return None;
        }
        #[cfg(debug_assertions)]
        self.hashed.set(self.hashed.get() + name.len() as u64);
        self.ids.get(name).copied()
    }

    /// The atom of a node placed with `name`, counting the node, or
    /// `NO_ATOM` for a name longer than `LONGEST`.
    pub(crate) fn hold(&mut self, name: &Arc<[u8]>) -> u32 {
        if name.len() > LONGEST {
            return NO_ATOM;
        }
        if let Some(&atom) = self.ids.get(&**name) {
            self.nodes[atom as usize] += 1;
            return atom;
        }
        let atom = self.free.pop().unwrap_or_else(|| {
            self.nodes.push(0);
            (self.nodes.len() - 1) as u32
        });
        self.nodes[atom as usize] = 1;
        self.ids.insert(Arc::clone(name), atom);
        atom
    }

    /// Forgets a retired node named `name`; the name leaves with its last node.
    pub(crate) fn release(&mut self, name: &[u8], atom: u32) {
        let Some(count) = self.nodes.get_mut(atom as usize) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 && self.ids.remove(name).is_some() {
            self.free.push(atom);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.ids.len()
    }
}

/// What shape walks found: by shape and key, the slot (or absence) and the
/// fuel the walk spent, so a later lookup of the same name in the same shape
/// spends that fuel and walks nothing. A key is a name's atom, or for a name
/// of at most `LONGEST` bytes no live node has, `UNINTERNED` with its length,
/// since such a walk finds nothing and pays by the lengths it meets alone; a
/// longer name's walk is not remembered. A shape's keys and a live
/// atom's name never change; both identities are reused only after the
/// collector retires nodes, which empties the table. It is the realm's
/// alone, never in an image or a snapshot, a fixed 64 KiB once used, and an
/// entry is overwritten by any other that hashes to its place.
#[derive(Default)]
pub(crate) struct Walks(Box<[Walk]>);

#[derive(Clone, Copy)]
pub(crate) struct Walk {
    shape: u32,
    key: u32,
    slot: u32,
    fuel: u32,
}

/// The key bit of a name no live node has; below it, its length.
pub(crate) const UNINTERNED: u32 = 1 << 31;
const WALKS: usize = 4096;
const EMPTY: Walk = Walk {
    shape: u32::MAX,
    key: 0,
    slot: u32::MAX,
    fuel: 0,
};

impl Walks {
    #[inline]
    fn place(shape: u32, key: u32) -> usize {
        let word = (u64::from(shape) << 32) | u64::from(key);
        (word.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - WALKS.trailing_zeros())) as usize
    }

    /// The slot and fuel of the walk of `key` in `shape`, if remembered.
    #[inline]
    pub(crate) fn get(&self, shape: u32, key: u32) -> Option<(Option<usize>, u64)> {
        let walk = self.0.get(Self::place(shape, key))?;
        (walk.shape == shape && walk.key == key).then(|| {
            let slot = (walk.slot != u32::MAX).then_some(walk.slot as usize);
            (slot, u64::from(walk.fuel))
        })
    }

    pub(crate) fn put(&mut self, shape: u32, key: u32, slot: Option<usize>, fuel: u64) {
        let slot = match slot {
            None => u32::MAX,
            Some(slot) => match u32::try_from(slot) {
                Ok(slot) if slot != u32::MAX => slot,
                _ => return,
            },
        };
        let Ok(fuel) = u32::try_from(fuel) else {
            return;
        };
        if self.0.is_empty() {
            self.0 = vec![EMPTY; WALKS].into_boxed_slice();
        }
        self.0[Self::place(shape, key)] = Walk {
            shape,
            key,
            slot,
            fuel,
        };
    }

    /// Forgets every walk: shape or atom identities are about to be reused.
    pub(crate) fn clear(&mut self) {
        self.0.fill(EMPTY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_tail_hashes_as_a_zero_padded_word() {
        let data: Vec<u8> = (0..LONGEST + 8).map(|i| (i * 13 + 19) as u8).collect();
        for start in 0..8 {
            for len in 0..=LONGEST {
                let name = &data[start..start + len];
                let mut expected = NameHasher::default();
                let mut chunks = name.chunks_exact(8);
                for chunk in &mut chunks {
                    expected.mix(u64::from_le_bytes(chunk.try_into().unwrap()));
                }
                let tail = chunks.remainder();
                let mut padded = [0; 8];
                padded[..tail.len()].copy_from_slice(tail);
                expected.mix(u64::from_le_bytes(padded) ^ ((tail.len() as u64) << 56));
                let mut actual = NameHasher::default();
                actual.write(name);
                assert_eq!(
                    actual.finish(),
                    expected.finish(),
                    "start {start}, length {len}"
                );
            }
        }
    }

    #[test]
    fn a_name_longer_than_the_longest_interned_has_no_atom_and_is_not_hashed() {
        let mut atoms = Atoms::default();
        let long: Arc<[u8]> = Arc::from(vec![b'm'; LONGEST + 1]);
        assert_eq!(atoms.hold(&long), NO_ATOM);
        assert_eq!((atoms.get(&long), atoms.len()), (None, 0));
        let short: Arc<[u8]> = Arc::from(vec![b'm'; LONGEST]);
        let atom = atoms.hold(&short);
        assert_eq!(atoms.get(&short), Some(atom));
        #[cfg(debug_assertions)]
        assert_eq!(atoms.hashed.get(), LONGEST as u64);
    }

    #[test]
    fn a_name_leaves_with_its_last_node_and_its_atom_is_reused() {
        let mut atoms = Atoms::default();
        let x: Arc<[u8]> = Arc::from(&b"x"[..]);
        let y: Arc<[u8]> = Arc::from(&b"y"[..]);
        let a = atoms.hold(&x);
        assert_eq!(atoms.hold(&Arc::from(&b"x"[..])), a);
        let b = atoms.hold(&y);
        assert_ne!(a, b);
        atoms.release(b"x", a);
        assert_eq!(atoms.get(b"x"), Some(a));
        atoms.release(b"x", a);
        assert_eq!((atoms.get(b"x"), atoms.len()), (None, 1));
        assert_eq!(atoms.hold(&Arc::from(&b"z"[..])), a);
        assert_eq!(atoms.get(b"y"), Some(b));
    }
}
