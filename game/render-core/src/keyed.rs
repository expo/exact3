//! A game's shader keys installed in two steps (LLP 1187 D3): prepared, which
//! checks every registration against the table and changes nothing, then
//! committed, which cannot fail. A host registers the bundle's manifest with its
//! device between the two, so a refusal by either leaves both as they were.
use crate::Renderer;
#[cfg(not(target_arch = "wasm32"))]
use crate::ShaderKeys;
#[cfg(not(target_arch = "wasm32"))]
use exact_gpu_device::ShaderKey;

impl Renderer {
    /// Materializes every registered pipeline (including lazy ones) on the first frame.
    /// Used by shader census and offline bundle capture so every registered pipeline
    /// variant appears without needing to draw each one.
    pub fn materialize_pipelines(&mut self) {
        self.gpu.eager_pipelines = true;
    }
}

/// What adding a producer gives: on a native host, the refusal of a shader the
/// installed keys refuse; a page installs none.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type Added = Result<(), String>;
#[cfg(target_arch = "wasm32")]
pub(crate) type Added = ();

/// A table every registration of one renderer was checked against, with each
/// producer's key, ready to commit.
#[cfg(not(target_arch = "wasm32"))]
#[must_use = "a prepared table is installed by commit_shader_keys"]
pub struct PreparedKeys {
    keys: ShaderKeys,
    found: Vec<ShaderKey>,
    pixel: Option<ShaderKey>,
    renderer: u64,
    slots: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl Renderer {
    /// Finds the producer and generated line count for a refused WGSL module.
    /// Modules are made in registration order, so the first matching source
    /// also owns the first refusal when producers share identical text.
    pub fn shader_origin(&self, source: &str) -> Option<(&'static str, usize)> {
        #[cfg(not(exact_baked_shaders))]
        {
            let slot = self.slots.iter().find(|slot| slot.shader.text == source)?;
            let prelude = source.strip_suffix(&slot.registered.shader)?;
            Some((slot.shader.name, prelude.matches('\n').count()))
        }
        #[cfg(exact_baked_shaders)]
        {
            let _ = source;
            None
        }
    }

    /// Has every producer added from here on record what selects its shader's
    /// text (`Registrar::shader_part`), for a sink that asks: a game's build
    /// baking its bundle, or a host whose device compiles no source. A renderer
    /// that never asks records nothing. Refused once a producer was added.
    pub fn record_selections(&mut self) -> Result<(), String> {
        if !self.slots.is_empty() {
            return Err(
                "selections are recorded from before the first producer; fix: \
                        ask for them on a renderer with no producer"
                    .into(),
            );
        }
        self.record = true;
        Ok(())
    }

    /// Checks every registration against `keys`, changing nothing: each one's
    /// selection must have a row whose key is the key of the text this build
    /// assembles for it (`ShaderKeys::key`), and no frame may have made a module.
    /// Every refusal is given, one a line.
    pub fn prepare_shader_keys(&self, keys: ShaderKeys) -> Result<PreparedKeys, String> {
        if self.gpu.made_any() {
            return Err(
                "shader keys are installed after a frame made a module; fix: \
                        install them before the first frame"
                    .into(),
            );
        }
        let mut found = Vec::with_capacity(self.slots.len());
        let mut refused = Vec::new();
        for slot in &self.slots {
            match key_of(&keys, &slot.registered, &slot.shader.text) {
                Ok(key) => found.push(key),
                Err(e) => refused.push(e),
            }
        }
        if !refused.is_empty() {
            return Err(refused.join("\n"));
        }
        let pixel = keys.0.get(&pixel_clear()).map(|row| row.key);
        Ok(PreparedKeys {
            keys,
            found,
            pixel,
            renderer: self.identity,
            slots: self.slots.len(),
        })
    }

    /// Installs a table `prepare_shader_keys` checked on this renderer: from here
    /// on every module is created by its key.
    ///
    /// # Panics
    /// When `prepared` was checked on another renderer, or before a producer was
    /// added: prepare it again.
    pub fn commit_shader_keys(&mut self, prepared: PreparedKeys) {
        assert!(
            (prepared.renderer, prepared.slots) == (self.identity, self.slots.len()),
            "shader keys prepared for another renderer's registrations; fix: prepare them \
             on this renderer, after its last producer"
        );
        for (slot, key) in self.slots.iter_mut().zip(prepared.found) {
            slot.key = Some(key);
        }
        self.gpu.pixel_key = prepared.pixel;
        self.keys = Some(prepared.keys);
    }

    /// Whether a producer attached pixel views, so the game's table needs the
    /// pixel clear's row (`PIXEL_CLEAR`) and its bundle the clear's modules.
    pub fn requires_pixel_clear(&self) -> bool {
        self.pixel.is_some()
    }
}

/// The refusal of keys for a registration made with no selection recorded.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn unrecorded(name: &str) -> String {
    format!(
        "{name} was registered without its selection recorded, and this executor runs only \
         baked shaders; fix: ask the renderer to record selections (Renderer::record_selections, \
         Session::record_shader_selections) before its producers are added"
    )
}

#[cfg(not(target_arch = "wasm32"))]
/// A registration's selection: the parts it recorded, and the displayed time
/// where it asked for it, which modifies the text a declared selection names.
pub(crate) fn selection(registered: &crate::producer::Registered) -> Option<crate::Selection> {
    let mut words = registered.selection.clone()?;
    if registered.time.is_some() {
        words.extend([crate::keys::DISPLAYED_TICK, 0]);
    }
    let name = registered.name.to_string();
    Some(crate::Selection { name, words })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pixel_clear() -> crate::Selection {
    let name = crate::PIXEL_CLEAR.to_string();
    crate::Selection {
        name,
        words: Vec::new(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn key_of(
    keys: &crate::ShaderKeys,
    registered: &crate::producer::Registered,
    text: &str,
) -> Result<exact_gpu_device::ShaderKey, String> {
    if !registered.record {
        return Err(crate::keyed::unrecorded(registered.name));
    }
    if registered.pixel.is_some() {
        #[cfg(exact_baked_shaders)]
        let clear = "";
        #[cfg(not(exact_baked_shaders))]
        let clear = crate::pixel::CLEAR;
        keys.key(&pixel_clear(), clear)?;
    }
    let named = |e: String| match registered.named.is_empty() {
        true => e,
        false => format!("{e} (its parts name {})", registered.named.join(", ")),
    };
    match selection(registered) {
        Some(selection) => keys.key(&selection, text).map_err(named),
        None => Err(crate::keys::undeclared(registered.name)),
    }
}
