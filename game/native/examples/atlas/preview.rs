use super::scene::{producers, replace_sheet, Scene};
use exact_game_core::{Identity, Settings, Sim, Size, View, ViewId};
use exact_game_render_core::{Renderer, ShaderKeys, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Frame, Handle, Kind, PresentTarget, SampleCount, Size as Pixels,
    SurfaceId, Texture, TextureDesc, TextureUsage,
};

pub struct Preview {
    renderer: Renderer,
    sim: Sim,
    view: View,
    target: Handle<Texture>,
    extent: [u32; 2],
    red: bool,
}

impl Preview {
    pub fn new(size: Size, scale: f32, generation: u32, keys: ShaderKeys) -> Result<Self, String> {
        let mut renderer = Renderer::new(Capabilities::BASE_INSTANCE, generation, 1);
        renderer.record_selections()?;
        producers(&mut renderer);
        renderer.install_shader_keys(keys)?;
        Ok(Self {
            renderer,
            sim: Sim::new::<Scene>((), 0, Identity::default()).map_err(|e| e.to_string())?,
            view: View::new(ViewId(0), size, scale),
            target: Handle::new(0, generation),
            extent: [0, 0],
            red: true,
        })
    }

    pub fn edit(&mut self) {
        self.red = !self.red;
        replace_sheet(&mut self.renderer, self.red);
    }

    pub fn resize(&mut self, size: Size, scale: f32) {
        self.view.resize(size, scale);
    }

    fn destination(&self) -> PresentTarget {
        PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: self.target,
        }
    }

    pub fn frame(&mut self, ticks: u64) -> Result<Frame, String> {
        let pixels = self.view.size_pixels();
        let mut prepare = Vec::new();
        if self.extent != pixels {
            if self.extent != [0, 0] {
                let old = self.destination();
                prepare.extend(
                    self.renderer
                        .retire_resized_view_target(old, self.view.id())
                        .commands,
                );
                prepare.push(Command::Destroy(
                    Kind::Texture,
                    Handle::new(self.target.index, self.target.generation),
                ));
                self.target.index += 1;
                if self.target.index >= exact_game_render_core::HANDLE_BASE {
                    return Err("view target handles exhausted".into());
                }
            }
            self.extent = pixels;
            let [width, height] = pixels;
            prepare.push(Command::CreateTexture(
                self.target,
                TextureDesc {
                    size: Pixels { width, height },
                    format: TARGET_FORMAT,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ));
        }
        self.renderer.advance(
            &mut self.sim,
            &mut [&mut self.view],
            ticks,
            &Settings::default(),
        );
        let mut frame = self
            .renderer
            .frame(&self.sim, &self.view, 1.0, self.destination());
        frame.commands.splice(..0, prepare);
        Ok(frame)
    }
}
