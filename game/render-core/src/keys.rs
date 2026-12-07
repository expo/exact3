//! Baked shaders named by key (LLP 1187 D3). Each registration records what
//! selects its shader text as data, its selection: the producer's name and the
//! words its registration recorded. A game's build reads the selections, bakes
//! the text each one assembles, and writes the table from selection to key that a
//! session installs when its executor compiles no source.
use exact_gpu_device::ShaderKey;
use std::collections::BTreeMap;

/// What selects one shader's text: the renderer that assembles it, and the
/// words its registration recorded (`Registrar::shader_part`), in order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Selection {
    pub name: String,
    pub words: Vec<u32>,
}

/// The pixel clear's selection: one fixed module outside the producer list.
pub const PIXEL_CLEAR: &str = "pixel-clear";

/// The part the core records for a producer that asks for the displayed tick.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const DISPLAYED_TICK: u32 = u32::MAX;

const MAGIC: &[u8; 8] = b"EXGSKEY1";

/// A selection's row: the key of the text it assembled when the bundle was baked,
/// and that text's digest, which a development build holds its own text to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub key: ShaderKey,
    pub text: u64,
}

impl Row {
    pub fn new(key: ShaderKey, text: &str) -> Row {
        let text = text_digest(text);
        Row { key, text }
    }
}

/// The digest of a module's text a row keeps (FNV-1a over its bytes): a check
/// that the bundle was baked from this build's text, not a key.
pub fn text_digest(text: &str) -> u64 {
    exact_game_core::data::fnv1a(text.as_bytes())
}

/// The key of a module's text: what its baked artifact is registered under
/// (`exact_gpu_manifest::shader_text_key`). A keyed install holds every row to it.
#[cfg(not(target_arch = "wasm32"))]
pub fn text_key(text: &str) -> ShaderKey {
    exact_gpu_manifest::shader_text_key(text)
}

/// A selection as a refusal names it: the renderer's name and its words.
fn named(selection: &Selection) -> String {
    let words = selection.words.iter().map(|w| w.to_string());
    format!(
        "{} [{}]",
        selection.name,
        words.collect::<Vec<_>>().join(" ")
    )
}

/// A table being built from registrations: each row is inserted once, with what
/// registered it. An identical row is accepted again; another key for a selection
/// already held is refused, naming both registrations.
#[derive(Clone, Debug, Default)]
pub struct TableBuilder {
    table: ShaderKeys,
    from: BTreeMap<Selection, String>,
}

impl TableBuilder {
    pub fn insert(&mut self, selection: Selection, row: Row, from: &str) -> Result<(), String> {
        match self.table.0.get(&selection) {
            Some(held) if *held == row => Ok(()),
            Some(_) => Err(format!(
                "{} is given two keys, by {} and by {from}: one selection assembles two \
                 texts; fix: record what selects the text (Registrar::shader_part)",
                named(&selection),
                self.from[&selection]
            )),
            None => {
                self.from.insert(selection.clone(), from.to_string());
                self.table.0.insert(selection, row);
                Ok(())
            }
        }
    }

    /// Inserts every row of `keys`, and gives every refusal.
    pub fn merge(&mut self, keys: &ShaderKeys, from: &str) -> Result<(), Vec<String>> {
        let refused = keys
            .0
            .iter()
            .filter_map(|(s, row)| self.insert(s.clone(), *row, from).err())
            .collect::<Vec<_>>();
        refused.is_empty().then_some(()).ok_or(refused)
    }

    pub fn table(self) -> ShaderKeys {
        self.table
    }
}

/// A game's table from selection to key, which its bundle begins with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShaderKeys(pub BTreeMap<Selection, Row>);

impl ShaderKeys {
    /// The table's bytes: `EXGSKEY1`, a little-endian u32 row count, then each row
    /// in order: the name's length and bytes, the word count and words, the key, and
    /// the text's digest as a little-endian u64.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend((self.0.len() as u32).to_le_bytes());
        for (selection, row) in &self.0 {
            out.extend((selection.name.len() as u32).to_le_bytes());
            out.extend(selection.name.as_bytes());
            out.extend((selection.words.len() as u32).to_le_bytes());
            for word in &selection.words {
                out.extend(word.to_le_bytes());
            }
            out.extend(row.key.0);
            out.extend(row.text.to_le_bytes());
        }
        out
    }

    /// Reads a table from the start of a bundle, and gives back the bytes after
    /// it: the executor's manifest. Refuses rows out of order, a repeated row and
    /// a truncated one.
    pub fn decode(bytes: &[u8]) -> Result<(ShaderKeys, &[u8]), String> {
        let refused =
            || "malformed shader key table; fix: rebuild the game's shader bundle".to_string();
        let mut at = bytes.strip_prefix(MAGIC.as_slice()).ok_or_else(refused)?;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let (head, rest) = at.split_at_checked(n).ok_or_else(refused)?;
            at = rest;
            Ok(head)
        };
        let word = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("four bytes"));
        let rows = word(take(4)?);
        let mut keys = BTreeMap::new();
        let mut last: Option<Selection> = None;
        for _ in 0..rows {
            let length = word(take(4)?) as usize;
            let name = String::from_utf8(take(length)?.to_vec()).map_err(|_| refused())?;
            let count = word(take(4)?) as usize;
            let words = take(count.checked_mul(4).ok_or_else(refused)?)?
                .chunks_exact(4)
                .map(word)
                .collect();
            let key = ShaderKey(take(32)?.try_into().expect("32 bytes"));
            let text = u64::from_le_bytes(take(8)?.try_into().expect("eight bytes"));
            let selection = Selection { name, words };
            if last.as_ref().is_some_and(|l| *l >= selection) {
                return Err(refused());
            }
            last = Some(selection.clone());
            keys.insert(selection, Row { key, text });
        }
        Ok((ShaderKeys(keys), at))
    }

    /// The key of `selection`, or the refusal that names it and the fix. Refuses a
    /// row whose key is not the key of `text`, the text this build assembles for
    /// the selection, in every build; a development build refuses a row whose text
    /// digest is another text's too.
    pub fn key(&self, selection: &Selection, text: &str) -> Result<ShaderKey, String> {
        let row = self.0.get(selection).copied().ok_or_else(|| {
            format!(
                "{} is not in the game's shader bundle, and this executor runs only baked \
                 shaders; fix: rebuild the game's shader bundle (gpu/census README, \
                 \"A game's shader bundle\")",
                named(selection)
            )
        })?;
        #[cfg(not(exact_baked_shaders))]
        {
            if cfg!(debug_assertions) && row.text != text_digest(text) {
                return Err(format!(
                    "{} was baked from other text than this build assembles: the game's shader \
                     bundle is stale; fix: rebuild it (gpu/census README, \"A game's shader \
                     bundle\")",
                    selection.name
                ));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if row.key != text_key(text) {
                return Err(format!(
                    "{} is keyed for another text than this build assembles: the game's shader \
                     bundle is stale or altered; fix: rebuild it (gpu/census README, \"A game's \
                     shader bundle\")",
                    named(selection)
                ));
            }
        }
        #[cfg(exact_baked_shaders)]
        let _ = text;
        Ok(row.key)
    }
}

/// The refusal of shader text no selection was recorded for: a producer's own
/// text, or text a game wrote, reaches a keyed executor only once declared.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn undeclared(name: &str) -> String {
    format!(
        "{name} registers shader text with no recorded selection, and this executor runs only \
         baked shaders; fix: declare the text by recording what selects it with \
         Registrar::shader_part, register it in the game's producers, and rebuild the game's \
         shader bundle"
    )
}
