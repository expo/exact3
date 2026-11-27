//! Sparse integer directory. Branch bits decrease along a path, bounding lookup
//! by the width of a key. A retained root copies only the path being written.
use alloc::rc::Rc;

#[derive(Clone)]
enum Node<T> {
    Entry(u64, T),
    Fork {
        bit: u64,
        children: [Rc<Node<T>>; 2],
    },
}
#[derive(Clone)]
pub(crate) struct Directory<T>(Option<Rc<Node<T>>>);
impl<T> Default for Directory<T> {
    fn default() -> Self {
        Self(None)
    }
}
fn side(key: u64, bit: u64) -> usize {
    usize::from(key & bit != 0)
}
impl<T: Clone> Directory<T> {
    fn entry(&self, key: u64) -> Option<(u64, &T)> {
        let mut node = self.0.as_deref()?;
        loop {
            match node {
                Node::Entry(k, v) => return Some((*k, v)),
                Node::Fork { bit, children } => node = &children[side(key, *bit)],
            }
        }
    }
    pub fn get(&self, key: u64) -> Option<&T> {
        self.entry(key).filter(|(k, _)| *k == key).map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: u64) -> Option<&mut T> {
        let mut node = self.0.as_mut()?;
        loop {
            match Rc::make_mut(node) {
                Node::Entry(k, v) => return (*k == key).then_some(v),
                Node::Fork { bit, children } => node = &mut children[side(key, *bit)],
            }
        }
    }
    pub fn put(&mut self, key: u64, value: T) {
        let Some((old, _)) = self.entry(key) else {
            self.0 = Some(Rc::new(Node::Entry(key, value)));
            return;
        };
        if old == key {
            *self.get_mut(key).unwrap() = value;
            return;
        }
        let split = 1 << (63 - (old ^ key).leading_zeros());
        let mut link = self.0.as_mut().unwrap();
        while matches!(link.as_ref(),Node::Fork{bit,..} if *bit>split) {
            let Node::Fork { bit, children } = Rc::make_mut(link) else {
                unreachable!()
            };
            link = &mut children[side(key, *bit)];
        }
        let new = Rc::new(Node::Entry(key, value));
        let old = link.clone();
        let children = if side(key, split) == 0 {
            [new, old]
        } else {
            [old, new]
        };
        *link = Rc::new(Node::Fork {
            bit: split,
            children,
        });
    }
    pub fn remove(&mut self, key: u64) {
        fn erase<T: Clone>(node: &mut Rc<Node<T>>, key: u64) -> bool {
            match Rc::make_mut(node) {
                Node::Entry(k, _) => *k == key,
                Node::Fork { bit, children } => {
                    let i = side(key, *bit);
                    if erase(&mut children[i], key) {
                        *node = children[1 - i].clone();
                    }
                    false
                }
            }
        }
        if self.0.as_mut().is_some_and(|n| erase(n, key)) {
            self.0 = None;
        }
    }
}
