//! A game's shader keys, for a device that compiles no source (LLP 1187 D3):
//! the session's renderer records its selections when asked before `make`, and
//! a table is checked against it before anything is installed.
use crate::Session;
use exact_game_render_core::{PreparedKeys, ShaderKeys};

impl<V: crate::ViewStorage> Session<V> {
    /// The producer and generated line count of a refused WGSL module.
    pub fn shader_origin(&self, source: &str) -> Option<(&'static str, usize)> {
        self.renderer.as_ref()?.shader_origin(source)
    }

    /// Has the renderer `make` gives the world record what selects each shader's
    /// text, for a host that will install the game's shader keys: one given the
    /// game's bundle. Refused once the world is made.
    pub fn record_shader_selections(&mut self) -> Result<(), String> {
        if self.renderer.is_some() {
            return Err(
                "shader selections are recorded from before make; fix: ask for \
                        them before the world is made"
                    .into(),
            );
        }
        self.record_selections = true;
        Ok(())
    }

    /// Checks the game's shader keys against the renderer's registrations and
    /// changes nothing (`Renderer::prepare_shader_keys`).
    pub fn prepare_shader_keys(&self, keys: ShaderKeys) -> Result<PreparedKeys, String> {
        let renderer = self.renderer.as_ref().ok_or(
            "shader keys are installed before the world is made; fix: install them after make",
        )?;
        renderer.prepare_shader_keys(keys)
    }

    /// Installs keys `prepare_shader_keys` checked; it cannot fail.
    ///
    /// # Panics
    /// When the session has no world, or the keys were prepared on another
    /// renderer: prepare them on this session's.
    pub fn commit_shader_keys(&mut self, prepared: PreparedKeys) {
        let renderer = self.renderer.as_mut();
        renderer
            .expect("prepared on this session's renderer")
            .commit_shader_keys(prepared);
    }
}
