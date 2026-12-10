use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl BoxStyle {
    /// A refusal contributed by this box to a visible subtree.
    pub fn layout_refusal(&self, text: &str, text_style: &TextStyle) -> Option<LayoutRefusal> {
        let visible = self.display == Display::Contents
            && self.writing.mode.is_unsupported()
            && renders_text(text, text_style.white_space);
        self.admission(text_style, visible.then_some(TextClass::Visible))
    }

    #[inline(never)]
    pub(super) fn admission(
        &self,
        text_style: &TextStyle,
        text: Option<TextClass>,
    ) -> Option<LayoutRefusal> {
        if self.display == Display::None {
            return None;
        }
        if self.writing.mode.is_unsupported()
            && (self.display != Display::Contents
                || text.is_some_and(|class| class.renders(text_style.white_space)))
        {
            return Some(LayoutRefusal::UnsupportedWritingMode);
        }
        if let Some(property) = text_style.properties.as_ref().and_then(|p| {
            p.unsupported(
                text_style,
                matches!(
                    self.display,
                    Display::Block | Display::FlowRoot | Display::InlineBlock
                )
                .then_some(self.writing),
            )
        }) {
            return Some(LayoutRefusal::UnlinkedSolver(property));
        }
        for value in self.size.iter().chain(&self.min_size).chain(&self.max_size) {
            if let LengthValue::Keyword(k) = value {
                let admitted = self.display != Display::Contents
                    && matches!(
                        k,
                        SizeKeyword::MinContent
                            | SizeKeyword::MaxContent
                            | SizeKeyword::FitContent
                            | SizeKeyword::Stretch
                    );
                if !admitted {
                    return Some(LayoutRefusal::UnlinkedSolver(k.name()));
                }
            }
        }
        if let LengthValue::Keyword(k) = self.flex_basis {
            return Some(LayoutRefusal::UnlinkedSolver(k.name()));
        }
        None
    }
}

#[derive(Clone, Copy)]
pub(super) enum TextClass {
    Space,
    Newline,
    Visible,
}

pub(super) struct StoredText {
    pub(super) bytes: String,
    pub(super) version: TextVersion,
    class: TextClass,
    #[cfg(test)]
    classified_parts: std::cell::Cell<usize>,
}

impl StoredText {
    pub(super) fn new(bytes: String, version: TextVersion) -> Self {
        let mut text = Self {
            bytes,
            version,
            class: TextClass::Space,
            #[cfg(test)]
            classified_parts: Default::default(),
        };
        text.class = text.classify();
        text
    }

    /// Classify the text once on write so style edits read only its summary.
    /// Each part is read in one vectorized pass, so whitespace runs of any kind stay bounded.
    fn classify(&self) -> TextClass {
        let mut class = TextClass::Space;
        for part in self.bytes.as_bytes().chunks(TEXT_PART_BYTES) {
            #[cfg(test)]
            self.classified_parts.set(self.classified_parts.get() + 1);
            match classify_part(part) {
                TextClass::Space => {}
                TextClass::Newline => class = TextClass::Newline,
                TextClass::Visible => return TextClass::Visible,
            }
        }
        class
    }
}

/// Uses exported through display:contents, and uses already inside a box that
/// cannot consume them. A flex formatting context consumes its in-flow items.
#[derive(Debug, Default, Copy, Clone, PartialEq)]
pub(super) struct KeywordUses {
    pub(super) items: u32,
    pub(super) unread: u32,
}
impl TextClass {
    fn renders(self, rule: WhiteSpace) -> bool {
        match rule {
            WhiteSpace::Normal | WhiteSpace::Nowrap => matches!(self, Self::Visible),
            WhiteSpace::PreLine => !matches!(self, Self::Space),
            _ => true,
        }
    }
}

impl TreeNode {
    pub(super) fn text_class(&self) -> Option<TextClass> {
        self.text.as_ref().map(|text| text.class)
    }

    #[inline(never)]
    pub(super) fn replace_refusal(&mut self, refusal: Option<LayoutRefusal>) -> (u32, u32) {
        let old = self.refusal.as_deref().copied();
        if old != refusal {
            self.refusal = refusal.map(Box::new);
        }
        (u32::from(old.is_some()), u32::from(refusal.is_some()))
    }

    // One body for the edits that read it: the count is kept by every edit of the
    // tree and each undo, and a tree with no keyword pays for it in code alone.
    #[inline(never)]
    pub(super) fn keyword_uses(&self) -> KeywordUses {
        let mut uses = self.keyword_children;
        let authored = u32::from(self.style.flex_item_keywords != FlexItemKeywords::default());
        match self.style.display {
            Display::Contents => {
                uses.unread += authored;
                return uses;
            }
            Display::Flex | Display::InlineFlex => (),
            _ => uses.unread += uses.items,
        }
        uses.items = authored;
        if self.style.display == Display::None
            || matches!(self.style.position, Position::Fixed | Position::Absolute)
        {
            uses.unread += uses.items;
            uses.items = 0;
        }
        uses
    }
}

impl SimpleTree {
    pub(crate) fn unsupported_boxes(&self, k: NodeKey) -> u32 {
        if k.is_anonymous_text() {
            return u32::from(self.style(k).admission(self.text_style(k), None).is_some());
        }
        let node = self.node(k);
        if node.style.display == Display::None {
            0
        } else {
            node.unsupported_boxes
        }
    }
    /// Follow only a child whose subtree contains a participating refused box.
    pub(crate) fn subtree_refusal(&self, mut key: NodeKey) -> Option<LayoutRefusal> {
        if key.is_anonymous_text() {
            return self.style(key).admission(self.text_style(key), None);
        }
        let root = key;
        let mut next = 0;
        loop {
            let node = self.node(key);
            if node.unsupported_boxes != 0 && node.style.display != Display::None {
                if let Some(&reason) = node.refusal.as_deref() {
                    return Some(reason);
                }
                if let Some(child) = node
                    .refusing_children
                    .next(next)
                    .and_then(|i| node.children.get(i))
                {
                    key = *child;
                    next = 0;
                    continue;
                }
            }
            if key == root {
                return None;
            }
            next = self.child_index(key).unwrap() + 1;
            key = node.parent.unwrap();
        }
    }

    pub(super) fn adjust_unsupported(&mut self, parent: Option<NodeKey>, old: u32, new: u32) {
        let mut left = usize::MAX;
        self.advance_refusal(&mut RefusalWalk::new(parent, old, new), &mut left);
    }

    pub(super) fn adjust_child_refusal(&mut self, child: NodeKey, old: u32, new: u32) {
        let mut walk = RefusalWalk::new(self.parent(child), old, new).with_child(child);
        let mut left = usize::MAX;
        self.advance_refusal(&mut walk, &mut left);
    }

    #[inline(never)]
    pub(crate) fn advance_refusal(&mut self, walk: &mut RefusalWalk, left: &mut usize) -> bool {
        while let Some(key) = walk.next {
            if *left == 0 {
                return false;
            }
            if let Some((child, refused)) = walk.flag {
                let index = self.child_index(child).unwrap();
                if !self.edit_refusal_flags(key, |flags| flags.write_flag(index, refused, left)) {
                    return false;
                }
                walk.flag = None;
            }
            if *left == 0 {
                return false;
            }
            *left -= 1;
            #[cfg(test)]
            {
                self.vertical_visits += 1;
            }
            let n = self.node_mut(key);
            let before = n.unsupported_boxes;
            n.unsupported_boxes = before - walk.old + walk.new;
            if n.style.display == Display::None {
                walk.next = None;
                break;
            }
            let after = n.unsupported_boxes;
            walk.next = n.parent;
            walk.flag = pending_flag(walk.next, key, before, after);
        }
        true
    }
}

#[derive(Default)]
pub(crate) struct RefusalWalk {
    pub(super) next: Option<NodeKey>,
    flag: Option<(NodeKey, bool)>,
    old: u32,
    new: u32,
}

impl RefusalWalk {
    pub(super) fn new(next: Option<NodeKey>, old: u32, new: u32) -> Self {
        Self {
            next: next.filter(|_| old != new),
            flag: None,
            old,
            new,
        }
    }

    pub(super) fn with_child(mut self, child: NodeKey) -> Self {
        self.flag = pending_flag(self.next, child, self.old, self.new);
        self
    }
}

fn pending_flag(
    parent: Option<NodeKey>,
    child: NodeKey,
    before: u32,
    after: u32,
) -> Option<(NodeKey, bool)> {
    (parent.is_some() && (before == 0) != (after == 0)).then_some((child, after != 0))
}

impl SimpleTree {
    pub(super) fn edit_refusal_flags<T>(
        &mut self,
        parent: NodeKey,
        edit: impl FnOnce(&mut RefusingChildren) -> T,
    ) -> T {
        let flags = &mut self.node_mut(parent).refusing_children;
        #[cfg(test)]
        let before = flags.writes;
        let result = edit(flags);
        #[cfg(test)]
        {
            let writes = flags.writes - before;
            self.refusal_flag_writes += writes;
        }
        result
    }

    #[inline(never)]
    pub(super) fn advance_bitmap(
        &mut self,
        parent: NodeKey,
        edit: &mut BitmapEdit,
        left: &mut usize,
    ) -> bool {
        self.edit_refusal_flags(parent, |flags| flags.advance(edit, left))
    }
}

/// The direct children whose visible subtrees refuse, in source order. A
/// child edit shifts words of 64 flags instead of inspecting the siblings.
#[derive(Default)]
pub(super) struct RefusingChildren {
    bits: Option<Box<RefusalBits>>,
    #[cfg(test)]
    writes: usize,
}

#[derive(Default)]
struct RefusalBits {
    words: Vec<u64>,
    count: usize,
    #[cfg(test)]
    shifted_words: usize,
}

#[derive(Default)]
enum FlagEdit {
    #[default]
    Keep,
    Set(usize),
    Remove(usize, usize),
    Truncate(usize),
}

#[derive(Default)]
pub(super) struct BitmapEdit {
    flag: FlagEdit,
    extend_to: usize,
    shift: Option<WordShift>,
}

impl BitmapEdit {
    pub(super) fn setting(index: usize, refused: bool) -> Self {
        Self {
            flag: if refused {
                FlagEdit::Set(index)
            } else {
                FlagEdit::Keep
            },
            extend_to: 0,
            shift: None,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        matches!(self.flag, FlagEdit::Keep) && self.shift.is_none()
    }
}

struct WordShift {
    start: usize,
    end: usize,
    up: bool,
    carry: u64,
    written: usize,
}

impl WordShift {
    fn new(start: usize, end: usize, up: bool, moved: bool) -> Self {
        Self {
            start,
            end,
            up,
            carry: u64::from(moved) << if up { start % 64 } else { end % 64 },
            written: 0,
        }
    }

    fn advance(&mut self, bits: &mut RefusalBits, left: &mut usize) -> bool {
        let first = self.start / 64;
        let last = self.end / 64;
        let low = u64::MAX << (self.start % 64);
        let high = u64::MAX >> (63 - self.end % 64);
        let total = last - first + 1;
        let count = (total - self.written).min(*left);
        let end = self.written + count;
        let mut carry = self.carry;
        let (mut index, step, rotate, carry_bit) = if self.up {
            (first + self.written, 1, 1, 1)
        } else {
            (last.wrapping_sub(self.written), -1, 63, 1 << 63)
        };
        for _ in self.written..end {
            let word = &mut bits.words[index];
            let mut mask = u64::MAX;
            if index == first {
                mask &= low;
            }
            if index == last {
                mask &= high;
            }
            // The rotated mask admits only bits coming from inside this word's
            // shift interval. The boundary bit arrives from the carried word.
            let shifted = word.rotate_left(rotate);
            let incoming = mask.rotate_left(rotate) & !carry_bit;
            *word = (*word & !mask) | (((shifted & incoming) | carry) & mask);
            carry = shifted & carry_bit;
            index = index.wrapping_add_signed(step);
            #[cfg(test)]
            {
                bits.shifted_words += 1;
            }
        }
        *left -= count;
        self.written = end;
        self.carry = carry;
        end == total
    }
}

impl RefusingChildren {
    pub(super) fn count(&self) -> usize {
        self.bits.as_ref().map_or(0, |bits| bits.count)
    }

    #[cfg(test)]
    pub(super) fn set_count_for_test(&mut self, count: usize) {
        self.bits.as_mut().unwrap().count = count;
    }

    pub(super) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        core::iter::successors(self.next(0), |&index| self.next(index + 1))
    }

    fn next(&self, from: usize) -> Option<usize> {
        let start = from / 64;
        let mut mask = u64::MAX << (from % 64);
        for (i, &word) in self.bits.as_ref()?.words.get(start..)?.iter().enumerate() {
            let word = word & mask;
            if word != 0 {
                return Some((start + i) * 64 + word.trailing_zeros() as usize);
            }
            mask = u64::MAX;
        }
        None
    }

    fn has(&self, index: usize) -> bool {
        self.bits
            .as_ref()
            .and_then(|bits| bits.words.get(index / 64))
            .is_some_and(|word| word & (1 << (index % 64)) != 0)
    }

    pub(super) fn set(&mut self, index: usize, refused: bool) {
        let mut left = usize::MAX;
        self.write_flag(index, refused, &mut left);
    }

    pub(super) fn inserting(&self, index: usize, refused: bool) -> BitmapEdit {
        let mut edit = if refused {
            BitmapEdit::setting(index, true)
        } else {
            BitmapEdit::default()
        };
        if let Some(bits) = &self.bits {
            let len = bits.words.len() * 64;
            if index < len {
                let spills = bits.words.last().unwrap() >> 63 != 0;
                edit.extend_to = edit.extend_to.max(bits.words.len() + usize::from(spills));
                edit.shift = Some(WordShift::new(
                    index,
                    len - 1 + usize::from(spills),
                    true,
                    false,
                ));
            }
        }
        edit
    }

    pub(super) fn removing(&self, index: usize, remaining: usize) -> BitmapEdit {
        let Some(bits) = &self.bits else {
            return BitmapEdit::default();
        };
        let len = bits.words.len() * 64;
        let shift = (index < len && (bits.count > 1 || !self.has(index)))
            .then(|| WordShift::new(index, len - 1, false, false));
        BitmapEdit {
            flag: FlagEdit::Remove(index, remaining.div_ceil(64)),
            extend_to: 0,
            shift,
        }
    }

    pub(super) fn rotating(&self, from: usize, to: usize) -> BitmapEdit {
        let Some(bits) = &self.bits else {
            return BitmapEdit::default();
        };
        let start = from.min(to);
        let len = bits.words.len();
        if start / 64 >= len || from == to {
            return BitmapEdit::default();
        }
        let refused = self.has(from);
        let extend_to = if refused {
            len.max(to / 64 + 1)
        } else {
            len + usize::from(
                to < from && from / 64 >= len && bits.words.last().unwrap() >> 63 != 0,
            )
        };
        let end = from.max(to).min(extend_to * 64 - 1);
        BitmapEdit {
            extend_to,
            shift: Some(WordShift::new(start, end, to < from, refused)),
            flag: FlagEdit::Keep,
        }
    }

    #[inline(never)]
    fn write_flag(&mut self, index: usize, set: bool, left: &mut usize) -> bool {
        if self.has(index) == set {
            return true;
        }
        if set && !self.extend(index / 64, left) {
            return false;
        }
        if *left == 0 {
            return false;
        }
        *left -= 1;
        let mask = 1 << (index % 64);
        if set {
            let bits = self.bits.get_or_insert_with(Default::default);
            if index / 64 == bits.words.len() {
                bits.words.push(mask);
            } else {
                bits.words[index / 64] |= mask;
            }
            bits.count += 1;
        } else {
            let bits = self.bits.as_mut().unwrap();
            bits.words[index / 64] &= !mask;
            bits.count -= 1;
            if bits.count == 0 {
                self.bits = None;
            }
        }
        #[cfg(test)]
        {
            self.writes += 1;
        }
        true
    }

    #[inline(never)]
    fn extend(&mut self, to: usize, left: &mut usize) -> bool {
        if to == 0 {
            return true;
        }
        let bits = self.bits.get_or_insert_with(Default::default);
        let missing = to.saturating_sub(bits.words.len());
        let added = missing.min(*left);
        bits.words.resize(bits.words.len() + added, 0);
        *left -= added;
        #[cfg(test)]
        {
            self.writes += added;
        }
        added == missing
    }

    pub(super) fn advance(&mut self, edit: &mut BitmapEdit, left: &mut usize) -> bool {
        if let FlagEdit::Remove(index, len) = edit.flag {
            if !self.write_flag(index, false, left) {
                return false;
            }
            edit.flag = FlagEdit::Truncate(len);
        }
        if !self.extend(edit.extend_to, left) {
            return false;
        }
        if let Some(shift) = &mut edit.shift {
            #[cfg(test)]
            let before = shift.written;
            let done = shift.advance(self.bits.as_mut().unwrap(), left);
            #[cfg(test)]
            {
                self.writes += shift.written - before;
            }
            if !done {
                return false;
            }
            edit.shift = None;
        }
        match edit.flag {
            FlagEdit::Set(index) => return self.write_flag(index, true, left),
            FlagEdit::Truncate(len) => {
                if let Some(bits) = &mut self.bits {
                    bits.words.truncate(len);
                }
            }
            _ => (),
        }
        true
    }

    #[cfg(test)]
    pub(super) fn complete(&mut self, mut edit: BitmapEdit) {
        let mut left = usize::MAX;
        self.advance(&mut edit, &mut left);
    }
}

/// Classifies one `TEXT_PART_BYTES` slice in one pass that keeps two summary bytes,
/// so the compiler reads it a vector of bytes a step whichever of the five collapsible
/// bytes it holds. For a byte at most 0x20, `148 - 11 * byte` (wrapping) leaves the bits
/// of `HELD` clear exactly when the byte is collapsible, and sets `NEWLINE` only for a
/// newline; a byte above 0x20 renders.
fn classify_part(part: &[u8]) -> TextClass {
    const HELD: u8 = 0xc8;
    const NEWLINE: u8 = 0x02;
    let (mut marks, mut most) = (0u8, 0u8);
    for &byte in part {
        marks |= 148u8.wrapping_sub(byte.wrapping_mul(11));
        most = most.max(byte);
    }
    if most > b' ' || marks & HELD != 0 {
        TextClass::Visible
    } else if marks & NEWLINE != 0 {
        TextClass::Newline
    } else {
        TextClass::Space
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, LayoutReleases, SolverRegistry};

    fn vertical() -> BoxStyle {
        let mut style = BoxStyle::default();
        style.writing.mode = WritingMode::SidewaysRl;
        style
    }

    #[test]
    fn rollback_shifts_at_most_sixty_four_refusal_words_per_charge() {
        for size in [1_024, 8_192] {
            let mut tree = SimpleTree::default();
            let wide = tree.insert(None, BoxStyle::default());
            let narrow = tree.insert(None, BoxStyle::default());
            let children: Vec<_> = (0..size)
                .map(|i| {
                    tree.insert(
                        Some(wide),
                        if i % 2 == 0 {
                            BoxStyle::default()
                        } else {
                            vertical()
                        },
                    )
                })
                .collect();
            let moved = children[0];
            let mut job = LayoutReleases::default().into_job(
                1,
                1,
                tree,
                SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
            );
            let original = job.state_text();
            job.begin_txn();
            job.txn_reparent(moved, narrow, 0);
            let shifted = |job: &crate::LayoutJob| {
                job.tree
                    .node(wide)
                    .refusing_children
                    .bits
                    .as_ref()
                    .unwrap()
                    .shifted_words
            };
            let start = std::time::Instant::now();
            let initial_shifts = shifted(&job);
            let initial_writes = job.tree.refusal_flag_writes;
            let mut most = 0;
            let mut polls = 0;
            loop {
                let before = job.tree.refusal_flag_writes;
                let result = job.rollback_txn(&mut Budget::new(1));
                let words = job.tree.refusal_flag_writes - before;
                most = most.max(words);
                assert!(
                    words <= 64,
                    "one rollback charge shifts {words} refusal words"
                );
                polls += 1;
                assert!(polls <= size / 64 + 4, "rollback did not advance");
                if result.is_some() {
                    break;
                }
            }
            assert_eq!(shifted(&job) - initial_shifts, size / 64);
            assert_eq!(job.tree.refusal_flag_writes - initial_writes, size / 64);
            assert!(job
                .tree
                .node(wide)
                .refusing_children
                .indices()
                .eq((1..size).step_by(2)));
            assert_eq!(job.tree.children(wide), children);
            assert!(job.tree.children(narrow).is_empty());
            assert_eq!(job.state_text(), original);
            println!(
                "{size} children, {} shifted words, at most {most} per charge in {:?}",
                size / 64,
                start.elapsed()
            );
        }
    }

    #[test]
    fn a_style_edit_reads_the_cached_classification_of_contents_text() {
        for bytes in [131_072, 1_048_576] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, BoxStyle::default());
            let mut contents = BoxStyle {
                display: Display::Contents,
                ..BoxStyle::default()
            };
            let node = tree.insert(Some(root), contents.clone());
            let mut job = LayoutReleases::default().into_job(
                1,
                1,
                tree,
                SolverRegistry::new(|_, _| unreachable!("admission needs no solver")),
            );
            job.begin_txn();
            job.txn_set_text(node, " ".repeat(bytes));
            while !job.commit_txn(&mut Budget::new(1)) {}
            let reads = |job: &crate::LayoutJob| {
                job.tree
                    .node(node)
                    .text
                    .as_ref()
                    .unwrap()
                    .classified_parts
                    .get()
            };
            let prepared_parts = reads(&job);

            let original = job.state_text();
            contents.writing.mode = WritingMode::SidewaysRl;
            job.begin_txn();
            let start = std::time::Instant::now();
            job.txn_set_style(node, contents);
            let elapsed = start.elapsed();
            assert_eq!(reads(&job), prepared_parts, "a style edit read text bytes");
            assert_eq!(prepared_parts, bytes / TEXT_PART_BYTES);
            assert_eq!(job.tree().check_subtree(root), Ok(()));

            let mut with_newline = " ".repeat(bytes);
            with_newline.replace_range(bytes - 1.., "\n");
            job.txn_set_text(node, with_newline);
            assert_eq!(job.tree().check_subtree(root), Ok(()));
            job.tree.set_text_style(
                node,
                TextStyle {
                    white_space: WhiteSpace::PreLine,
                    ..Default::default()
                },
            );
            assert_eq!(
                job.tree().check_subtree(root),
                Err(LayoutRefusal::UnsupportedWritingMode)
            );
            while job.rollback_txn(&mut Budget::new(1)).is_none() {}
            assert_eq!(job.state_text(), original);
            assert_eq!(reads(&job), prepared_parts);
            println!("{bytes} bytes, {prepared_parts} preparation parts, zero parts in the style edit ({elapsed:?})");
        }
    }

    fn named(class: TextClass) -> &'static str {
        match class {
            TextClass::Space => "space",
            TextClass::Newline => "newline",
            TextClass::Visible => "visible",
        }
    }

    /// The rule a byte at a time: a newline, one of four other collapsible bytes, or a
    /// byte that renders.
    fn classified_bytewise(bytes: &[u8]) -> TextClass {
        let mut class = TextClass::Space;
        for &byte in bytes {
            match byte {
                b'\n' => class = TextClass::Newline,
                b' ' | b'\t' | b'\r' | b'\x0c' => {}
                _ => return TextClass::Visible,
            }
        }
        class
    }

    #[test]
    fn every_byte_is_classified_as_the_bytewise_rule_reads_it() {
        const LENGTHS: [usize; 9] = [1, 15, 16, 17, 63, 64, 65, 256, 1_000];
        let mut checked = 0;
        for fill in [b' ', b'\t', b'\n', b'\r', b'\x0c'] {
            for len in LENGTHS {
                for at in [0, len / 2, len - 1] {
                    for byte in 0..=u8::MAX {
                        let mut part = vec![fill; len];
                        part[at] = byte;
                        let (got, want) = (classify_part(&part), classified_bytewise(&part));
                        assert_eq!(named(got), named(want), "{byte:#04x} at {at} of {len}");
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 5 * LENGTHS.len() * 3 * 256);

        let cycled =
            |pattern: &str, len: usize| -> String { pattern.chars().cycle().take(len).collect() };
        let parts = 3 * TEXT_PART_BYTES + 5;
        for (pattern, class) in [
            (" \t\r\x0c", "space"),
            (" \t\n\r\x0c", "newline"),
            ("\r\n", "newline"),
        ] {
            let text = StoredText::new(cycled(pattern, parts), TextVersion(0));
            assert_eq!(named(text.class), class, "{pattern:?}");
            assert_eq!(text.classified_parts.get(), 4);
            let mut last = cycled(pattern, parts);
            last.replace_range(parts - 1.., "x");
            let text = StoredText::new(last, TextVersion(0));
            assert_eq!(named(text.class), "visible", "{pattern:?} then a letter");
        }
    }

    #[test]
    fn rollback_charges_each_ancestor_whose_refusal_flag_changes() {
        for depth in [65, 520] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, BoxStyle::default());
            let mut leaf = root;
            for _ in 0..depth {
                leaf = tree.insert(Some(leaf), BoxStyle::default());
            }
            let mut job = LayoutReleases::default().into_job(
                1,
                1,
                tree,
                SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
            );
            let original = job.state_text();
            job.begin_txn();
            job.txn_set_style(leaf, vertical());
            assert_eq!(
                job.tree().check_subtree(root),
                Err(LayoutRefusal::UnsupportedWritingMode)
            );

            let start = std::time::Instant::now();
            let initial = job.tree.refusal_flag_writes;
            let mut most = 0;
            let mut polls = 0;
            loop {
                let before = job.tree.refusal_flag_writes;
                let visits = job.tree.vertical_visits;
                let result = job.rollback_txn(&mut Budget::new(1));
                let writes = job.tree.refusal_flag_writes - before;
                most = most.max(writes);
                let work = writes + job.tree.vertical_visits - visits;
                assert!(
                    work <= 64,
                    "one rollback charge spends {work} on refusal repair"
                );
                polls += 1;
                assert!(polls <= depth, "rollback did not finish");
                if result.is_some() {
                    break;
                }
            }
            assert_eq!(job.tree.refusal_flag_writes - initial, depth);
            assert_eq!(job.tree().subtree_refusal(root), None);
            assert_eq!(job.state_text(), original);
            println!(
                "{depth} rollback flag writes, at most {most} per charge in {:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn rollback_charges_structural_and_ancestor_refusal_flags_together() {
        for depth in [64, 512] {
            let mut tree = SimpleTree::default();
            let former = tree.insert(None, BoxStyle::default());
            let leaf = tree.insert(Some(former), vertical());
            let root = tree.insert(None, BoxStyle::default());
            let mut bottom = root;
            for _ in 1..depth {
                bottom = tree.insert(Some(bottom), BoxStyle::default());
            }
            let mut job = LayoutReleases::default().into_job(
                1,
                1,
                tree,
                SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
            );
            let original = job.state_text();
            job.begin_txn();
            job.txn_reparent(leaf, bottom, 0);
            assert_eq!(job.tree().check_subtree(former), Ok(()));
            assert_eq!(
                job.tree().check_subtree(root),
                Err(LayoutRefusal::UnsupportedWritingMode)
            );

            let start = std::time::Instant::now();
            let initial = job.tree.refusal_flag_writes;
            let mut most = 0;
            loop {
                let before = job.tree.refusal_flag_writes;
                let result = job.rollback_txn(&mut Budget::new(1));
                let writes = job.tree.refusal_flag_writes - before;
                most = most.max(writes);
                assert!(
                    writes <= 64,
                    "one rollback charge writes {writes} refusal flags"
                );
                if result.is_some() {
                    break;
                }
            }
            assert_eq!(job.tree.refusal_flag_writes - initial, depth + 1);
            assert_eq!(job.state_text(), original);
            println!(
                "{} rollback flag writes, at most {most} per charge in {:?}",
                depth + 1,
                start.elapsed()
            );
        }
    }

    #[test]
    fn text_admission_checks_at_most_128_byte_blocks_per_step() {
        const BYTES_PER_STEP: usize = 128 * 128;
        for bytes in [131_072, 1_048_576] {
            let mut text = " ".repeat(bytes);
            text.replace_range(bytes - 1.., "x");
            let mut scan = TextScan::default();
            let start = std::time::Instant::now();
            for offset in (BYTES_PER_STEP..bytes).step_by(BYTES_PER_STEP) {
                assert_eq!(scan.part(&text, WhiteSpace::Normal), None);
                assert_eq!(scan.offset, offset);
            }
            assert_eq!(scan.part(&text, WhiteSpace::Normal), Some(true));
            assert_eq!(scan.offset, 0);
            println!(
                "{bytes} bytes, {} blocks in {:?}",
                bytes / 128,
                start.elapsed()
            );
        }
    }

    #[test]
    fn rollback_restores_admission_and_a_stale_branch_is_skipped() {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let first = tree.insert(Some(root), BoxStyle::default());
        let mut keyword = BoxStyle::default();
        keyword.size[0] = LengthValue::Keyword(SizeKeyword::Content);
        let orphan = tree.insert(Some(first), keyword);
        let last = tree.insert(Some(root), vertical());
        let missing = LayoutRefusal::UnlinkedSolver(SizeKeyword::Content.name());
        let writing = LayoutRefusal::UnsupportedWritingMode;
        assert_eq!(tree.subtree_refusal(root), Some(missing));
        let mut job = LayoutReleases::default().into_job(
            1,
            1,
            tree,
            SolverRegistry::new(|_, _| unreachable!("admission needs no solver")),
        );
        job.begin_txn();
        job.txn_remove_begin(first);
        assert!(job.txn_remove_step());
        job.txn_set_style(orphan, BoxStyle::default());
        assert_eq!(job.tree().subtree_refusal(root), Some(writing));
        assert_eq!(job.tree().subtree_refusal(orphan), None);
        while job.rollback_txn(&mut Budget::new(1)).is_none() {}
        assert_eq!(job.tree().parent(orphan), Some(first));
        assert_eq!(job.tree().subtree_refusal(root), Some(missing));

        // Seed an index entry whose child no longer has a visible refusal.
        job.tree.node_mut(orphan).refusal = None;
        assert_eq!(job.tree().subtree_refusal(root), Some(writing));
        job.tree.set_style(last, BoxStyle::default());
        assert_eq!(job.tree().subtree_refusal(root), None);
    }

    #[test]
    fn moving_neighbours_rotates_one_refusal_word() {
        for size in [8_192, 65_536] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, BoxStyle::default());
            for _ in 0..size {
                tree.insert(Some(root), BoxStyle::default());
            }
            let first = tree.children(root)[0];
            let last = tree.children(root)[size - 1];
            tree.set_style(first, vertical());
            tree.set_style(last, vertical());
            let now = std::time::Instant::now();
            tree.reparent(first, root, 1);
            let flags = &tree.node(root).refusing_children;
            assert_eq!(flags.bits.as_ref().unwrap().shifted_words, 1);
            assert_eq!(flags.next(0), Some(1));
            assert_eq!(flags.next(2), Some(size - 1));
            println!("{size} children, one bitmap word in {:?}", now.elapsed());
            tree.set_style(last, BoxStyle::default());
            tree.set_style(first, BoxStyle::default());
            assert!(tree.node(root).refusing_children.bits.is_none());
            assert_eq!(tree.subtree_refusal(root), None);
        }
    }

    #[test]
    fn moving_two_unmarked_tail_children_preserves_bitmap_length() {
        for size in [8_192, 65_536] {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, BoxStyle::default());
            for _ in 0..size {
                tree.insert(Some(root), BoxStyle::default());
            }
            let refusing = size / 2 - 1;
            let child = tree.children(root)[size - 1];
            tree.set_style(tree.children(root)[refusing], vertical());
            let words = size / 128;
            assert_eq!(
                tree.node(root)
                    .refusing_children
                    .bits
                    .as_ref()
                    .unwrap()
                    .words
                    .len(),
                words
            );
            let start = std::time::Instant::now();
            tree.reparent(child, root, size - 2);
            let flags = &tree.node(root).refusing_children;
            let bits = flags.bits.as_ref().unwrap();
            assert_eq!(bits.words.len(), words);
            assert_eq!(bits.shifted_words, 0);
            assert!(flags.indices().eq([refusing]));
            assert_eq!(tree.children(root)[size - 2], child);
            println!(
                "{size} children, {words} stored words, zero shifted words in {:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn rotations_and_splices_match_the_child_order_across_words() {
        let mut expected = vec![false; 257];
        let mut flags = RefusingChildren::default();
        for i in [3, 62, 63] {
            expected[i] = true;
            flags.set(i, true);
        }
        let check = |flags: &RefusingChildren, expected: &[bool]| {
            let found = std::iter::successors(flags.next(0), |i| flags.next(i + 1));
            assert!(found.eq(expected
                .iter()
                .enumerate()
                .filter_map(|(i, &set)| set.then_some(i))));
        };
        for (from, to) in [(200, 1), (64, 226), (226, 2), (63, 64), (64, 63), (2, 256)] {
            let refused = expected.remove(from);
            expected.insert(to, refused);
            flags.complete(flags.rotating(from, to));
            check(&flags, &expected);
        }
        for at in [0, 62, 63, 64, 128, 256] {
            expected.insert(at, true);
            flags.complete(flags.inserting(at, true));
            check(&flags, &expected);
            expected.remove(at);
            flags.complete(flags.removing(at, expected.len()));
            check(&flags, &expected);
        }
    }
}
