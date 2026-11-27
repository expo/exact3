use super::*;
use exact_game_spatial::Aabb;

const NONE: usize = usize::MAX;

pub(crate) fn union(a: Aabb, b: Aabb) -> Aabb {
    Aabb {
        min: minv(a.min, b.min),
        max: maxv(a.max, b.max),
    }
}
fn area(a: Aabb) -> f32 {
    let s = a.max - a.min;
    s.x * s.y + s.y * s.z + s.z * s.x
}

#[derive(Clone, Copy)]
struct Node {
    aabb: Aabb,
    parent: usize,
    children: [usize; 2],
    height: u32,
    first: u32,
}

#[derive(Clone)]
pub(crate) struct Tree {
    root: usize,
    nodes: Vec<Node>,
    free: Vec<usize>,
    leaves: Vec<usize>,
}
impl Default for Tree {
    fn default() -> Self {
        Self {
            root: NONE,
            nodes: Vec::new(),
            free: Vec::new(),
            leaves: Vec::new(),
        }
    }
}
impl Tree {
    fn alloc(&mut self, n: Node) -> usize {
        if let Some(i) = self.free.pop() {
            self.nodes[i] = n;
            i
        } else {
            self.nodes.push(n);
            self.nodes.len() - 1
        }
    }
    fn replace(&mut self, parent: usize, old: usize, new: usize) {
        if parent == NONE {
            self.root = new
        } else {
            let slot = usize::from(self.nodes[parent].children[1] == old);
            self.nodes[parent].children[slot] = new;
        }
        self.nodes[new].parent = parent;
    }
    fn sync(&mut self, i: usize) {
        let [a, b] = self.nodes[i].children.map(|j| self.nodes[j]);
        self.nodes[i].height = 1 + a.height.max(b.height);
        self.nodes[i].first = a.first.min(b.first);
        self.nodes[i].aabb = union(a.aabb, b.aabb);
    }
    fn refit(&mut self, mut i: usize) {
        while i != NONE {
            let [a, b] = self.nodes[i].children;
            let [ha, hb] = [a, b].map(|j| self.nodes[j].height);
            if ha.abs_diff(hb) > 1 {
                let (tall, short) = if ha > hb { (a, b) } else { (b, a) };
                let mut grandchildren = self.nodes[tall].children;
                grandchildren.sort_unstable_by(|&x, &y| {
                    let cost = |k: usize| {
                        (
                            self.nodes[k].height,
                            area(union(self.nodes[k].aabb, self.nodes[short].aabb)),
                            self.nodes[k].first,
                        )
                    };
                    let (hx, ax, kx) = cost(x);
                    let (hy, ay, ky) = cost(y);
                    hx.cmp(&hy)
                        .then_with(|| norm_zero(ax).total_cmp(&norm_zero(ay)))
                        .then(kx.cmp(&ky))
                });
                let [near, far] = grandchildren;
                self.replace(self.nodes[i].parent, i, tall);
                self.nodes[tall].children = [i, far];
                self.nodes[i].parent = tall;
                self.nodes[i].children = [short, near];
                self.nodes[near].parent = i;
                self.sync(i);
                i = tall;
            }
            self.sync(i);
            i = self.nodes[i].parent;
        }
    }
    pub fn remove(&mut self, id: u32) {
        let Some(leaf) = self.leaves.get_mut(id as usize) else {
            return;
        };
        let i = std::mem::replace(leaf, NONE);
        if i == NONE {
            return;
        }
        self.free.push(i);
        let p = self.nodes[i].parent;
        if p == NONE {
            self.root = NONE;
            return;
        }
        let [a, b] = self.nodes[p].children;
        let grand = self.nodes[p].parent;
        self.replace(grand, p, if i == a { b } else { a });
        self.free.push(p);
        self.refit(grand);
    }
    pub fn update(&mut self, id: u32, bound: Aabb) {
        if self.leaves.len() <= id as usize {
            self.leaves.resize(id as usize + 1, NONE)
        }
        let old = self.leaves[id as usize];
        if old != NONE && self.nodes[old].aabb.contains(&bound) {
            return;
        }
        self.remove(id);
        let margin = V::splat(0.05);
        let aabb = Aabb {
            min: bound.min - margin,
            max: bound.max + margin,
        };
        let leaf = self.alloc(Node {
            aabb,
            parent: NONE,
            children: [NONE; 2],
            height: 0,
            first: id,
        });
        self.leaves[id as usize] = leaf;
        let mut sibling = self.root;
        if sibling == NONE {
            self.root = leaf;
            return;
        }
        while self.nodes[sibling].height > 0 {
            let [a, b] = self.nodes[sibling].children;
            let cost = |j: usize| {
                let n = self.nodes[j];
                (area(union(n.aabb, aabb)) - area(n.aabb), n.first)
            };
            sibling = if cost(a) <= cost(b) { a } else { b };
        }
        let parent = self.nodes[sibling].parent;
        let branch = self.alloc(Node {
            aabb,
            parent,
            children: [sibling, leaf],
            height: 1,
            first: id,
        });
        self.replace(parent, sibling, branch);
        self.nodes[leaf].parent = branch;
        self.nodes[sibling].parent = branch;
        self.refit(branch);
    }
    /// Descend two subtrees together when a batch covers most leaves.
    pub fn pairs(&self, mut hit: impl FnMut(u32, u32)) {
        fn visit(tree: &Tree, i: usize, j: usize, hit: &mut impl FnMut(u32, u32)) {
            let a = &tree.nodes[i];
            let b = &tree.nodes[j];
            if i == j {
                if a.height > 0 {
                    let [l, r] = a.children;
                    visit(tree, l, l, hit);
                    visit(tree, l, r, hit);
                    visit(tree, r, r, hit);
                }
            } else if a.aabb.intersects(&b.aabb) {
                if a.height == 0 && b.height == 0 {
                    hit(a.first, b.first);
                } else if a.height >= b.height {
                    for k in a.children {
                        visit(tree, k, j, hit)
                    }
                } else {
                    for k in b.children {
                        visit(tree, i, k, hit)
                    }
                }
            }
        }
        if self.root != NONE {
            visit(self, self.root, self.root, &mut hit)
        }
    }
    pub fn query(&self, bound: Aabb, mut hit: impl FnMut(u32)) {
        // Parent links permit stackless traversal even for a deeply nested tree.
        let (mut at, mut from) = (self.root, NONE);
        while at != NONE {
            let n = self.nodes[at];
            let [a, b] = n.children;
            let next = if from == n.parent && bound.intersects(&n.aabb) {
                if n.height == 0 {
                    hit(n.first);
                    n.parent
                } else {
                    a
                }
            } else if from == a && n.height != 0 {
                b
            } else {
                n.parent
            };
            from = at;
            at = next;
        }
    }
}
