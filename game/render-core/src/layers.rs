//! Array textures a producer registers, and the layers a host writes into them
//! after start (LLP 1183.006 B8, B9). Only a producer that registers an array
//! reaches this module ([`LAYERS`]): a page that registers none links none of it.

use crate::gpu::{extent, Gpu, Writer};
use crate::producer::Registered;
use crate::renderer::{RenderFault, Renderer, Slot};
use exact_gpu_device::*;

/// A rectangle `[x, y, width, height]` of a layer of a producer's array to write,
/// and how many of its rows have been written.
#[derive(Clone, Copy)]
pub(crate) struct LayerWrite {
    pub slot: u32,
    pub array: u32,
    pub layer: u32,
    pub mip: u32,
    pub rect: [u32; 4],
    pub row: u32,
}

/// The bytes a frame writes into layers, unless the renderer is given another bound.
pub(crate) const LAYER_BYTES: u32 = 1 << 20;

/// Makes a producer's arrays: their layout entries and bindings, and their textures.
type MakeArrays = fn(
    &mut Gpu,
    &mut Writer,
    &Registered,
    &mut Vec<BindingLayout>,
    &mut Vec<(u32, Handle<Texture>, Handle<TextureView>)>,
) -> Vec<Handle<Texture>>;

/// What a producer that registers an array installs ([`crate::Registrar::array`]).
pub(crate) struct LayerHooks {
    pub mips: bool,
    pub make: MakeArrays,
    pub rebuild: fn(&mut Gpu, &[Slot]),
    pub admit: fn(&[Slot], &Registered),
}

pub(crate) static LAYERS: LayerHooks = LayerHooks {
    mips: false,
    make: make_arrays::<false>,
    rebuild: rewrite_layers::<false>,
    admit,
};

pub(crate) static MIPS: LayerHooks = LayerHooks {
    mips: true,
    make: make_arrays::<true>,
    rebuild: rewrite_layers::<true>,
    admit,
};

/// Refuses an array whose name an array of this producer or of one added before has:
/// a write by name reaches one array.
fn admit(slots: &[Slot], registered: &Registered) {
    let arrays = &registered.arrays;
    for (i, a) in arrays.iter().enumerate() {
        let before = slots.iter().flat_map(|s| &s.registered.arrays);
        if before.chain(&arrays[..i]).any(|b| b.name == a.name) {
            crate::refusal::layer_array(a.name, a.layers, a.size[0], a.size[1]);
        }
    }
}

/// Makes a producer's arrays and binds each in its group.
fn make_arrays<const MIPS: bool>(
    gpu: &mut Gpu,
    w: &mut Writer,
    registered: &Registered,
    entries: &mut Vec<BindingLayout>,
    textures: &mut Vec<(u32, Handle<Texture>, Handle<TextureView>)>,
) -> Vec<Handle<Texture>> {
    if MIPS || gpu.layer_write.is_none() {
        gpu.layer_write = Some(write_layers::<MIPS>);
    }
    let mut arrays = Vec::new();
    for array in &registered.arrays {
        let (texture, view) = (gpu.handle(), gpu.handle());
        let desc = TextureDesc {
            size: extent(array.size),
            format: array.format,
            usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            samples: SampleCount::One,
            layers: array.layers,
        };
        w.push(if !MIPS || array.levels == 1 {
            Command::CreateTexture(texture, desc)
        } else {
            Command::CreateMipTexture(texture, desc, array.levels)
        });
        w.push(Command::CreateTextureView(view, texture));
        entries.push(BindingLayout {
            binding: array.binding,
            visibility: Stages::Fragment,
            kind: BindingKind::TextureArray,
        });
        textures.push((array.binding, texture, view));
        arrays.push(texture);
    }
    arrays
}

/// After a rebuilt device: every layer of every producer, written again from what
/// the producer kept, in rectangles as wide as the bound lets a row be.
fn rewrite_layers<const MIPS: bool>(gpu: &mut Gpu, slots: &[Slot]) {
    let whole = gpu.fault(RenderFault::RebuildWholeRows);
    for (slot, s) in slots.iter().enumerate() {
        for (array, a) in s.registered.arrays.iter().enumerate() {
            let (bw, _) = a.format.block_size();
            let bpb = a.format.bytes_per_block();
            let widest = if whole {
                u32::MAX
            } else {
                (gpu.bound / bpb).max(1).saturating_mul(bw)
            };
            for mip in 0..if MIPS { a.levels } else { 1 } {
                let [width, height] = if MIPS { a.mip(mip).0 } else { a.size };
                for layer in 0..a.layers {
                    for x in (0..width).step_by(widest.min(width) as usize) {
                        gpu.writes.push(LayerWrite {
                            slot: slot as u32,
                            array: array as u32,
                            layer,
                            mip,
                            rect: [x, 0, widest.min(width - x), height],
                            row: 0,
                        });
                    }
                }
            }
        }
    }
}

/// Writes rows of the layers asked for, in the order asked, until the frame has
/// written the bound, and lets go of each write it finishes. A frame that writes
/// layer bytes changes what every view shows: the epoch advances before the frame
/// is stamped, so a view drawn before them draws again.
fn write_layers<const MIPS: bool>(renderer: &mut Renderer, w: &mut Writer) {
    let (gpu, slots) = (&mut renderer.gpu, &mut renderer.slots);
    let mut wrote = false;
    let (mut room, whole) = (gpu.bound, gpu.fault(RenderFault::LayerWriteWhole));
    let first = gpu.fault(RenderFault::LayerRowFirst);
    let mut done = 0;
    while let Some(&write) = gpu.writes.get(done) {
        let slot = &mut slots[write.slot as usize];
        let array = &slot.registered.arrays[write.array as usize];
        let [x, y, width, height] = write.rect;
        let (bw, bh) = array.format.block_size();
        let bpb = array.format.bytes_per_block() as usize;
        let pitch = array.format.row_bytes(width) as u32;
        let total_blk_rows = array.format.block_rows(height);
        let left = total_blk_rows - write.row;
        let mut rows = left.min(room / pitch);
        if whole {
            rows = left;
        }
        if rows == 0 {
            if room == gpu.bound {
                crate::refusal::layer_write(array.name, write.layer, x, y, width, height, 0);
            }
            break;
        }
        let (size, mip_offset) = if MIPS {
            array.mip(write.mip)
        } else {
            (array.size, 0)
        };
        let stride_bytes = array.format.row_bytes(size[0]) as usize;
        let x_bytes = (x / bw) as usize * bpb;
        let y_blk = y / bh;
        let pixels = slot.producer.layer(array.binding, write.layer);
        let offset = u32::try_from(w.bytes.len()).expect("a frame's bytes fit 4 GiB");
        for row in write.row..write.row + rows {
            let from = if first { y_blk } else { y_blk + row };
            let at = mip_offset + from as usize * stride_bytes + x_bytes;
            w.bytes.extend_from_slice(&pixels[at..at + pitch as usize]);
        }
        let y_px = write.row * bh;
        let region = Rect {
            x,
            y: y + y_px,
            width,
            height: (height - y_px).min(rows * bh),
        };
        let length = rows * pitch;
        let bytes = ByteRange { offset, length };
        let texture = gpu.array(write.slot, write.array);
        w.push(if MIPS && write.mip > 0 {
            Command::WriteTextureMip(texture, region, bytes, pitch, write.layer, write.mip)
        } else {
            Command::WriteTexture(texture, region, bytes, pitch, write.layer)
        });
        (room, w.written) = (room.saturating_sub(length), w.written + length as u64);
        #[cfg(debug_assertions)]
        {
            gpu.layer_bytes += length as u64;
        }
        gpu.writes[done].row += rows;
        done += usize::from(write.row + rows == total_blk_rows);
        wrote = !gpu.fault(RenderFault::LayerEpochStill);
    }
    gpu.writes.drain(..done);
    if gpu.fault(RenderFault::LayerQueueShrinks) {
        gpu.writes.shrink_to_fit();
    }
    renderer.epoch += u64::from(wrote);
}

impl Renderer {
    /// The bytes a frame writes into array layers, at most (a mebibyte unless
    /// stated): a larger write is carried over the frames that follow, in rows, in
    /// the order the writes were asked for.
    ///
    /// # Panics
    /// When the bound is under four bytes, or under a row of a write still waiting;
    /// the bound is then unchanged.
    pub fn layer_bound(&mut self, bytes: u32) {
        let waiting = self.gpu.writes.iter().find(|w| {
            let a = &self.slots[w.slot as usize].registered.arrays[w.array as usize];
            a.format.row_bytes(w.rect[2]) > u64::from(bytes)
        });
        if let Some(w) = waiting {
            let [x, y, width, height] = w.rect;
            let a = &self.slots[w.slot as usize].registered.arrays[w.array as usize];
            let name = a.name;
            let length = a.format.row_bytes(width) as usize * a.format.block_rows(height) as usize;
            crate::refusal::layer_write(name, w.layer, x, y, width, height, length);
        }
        let min_bound = self
            .slots
            .iter()
            .flat_map(|s| &s.registered.arrays)
            .map(|a| a.format.bytes_per_block())
            .max()
            .unwrap_or(4)
            .max(4);
        if bytes < min_bound {
            crate::refusal::layer_write("", 0, 0, 0, 1, 1, min_bound as usize);
        }
        self.gpu.bound = bytes;
    }

    /// The bytes a frame writes into array layers, at most, as
    /// [`layer_bound`](Self::layer_bound) last set them: what a host's arrival
    /// begins at.
    pub fn layer_bound_now(&self) -> u32 {
        self.gpu.bound
    }

    /// Asks that the rectangle `[x, y, width, height]` of a layer of the array a
    /// producer registered as `name` ([`crate::Registrar::array`]) be brought up to
    /// date with `rgba`, four bytes a pixel row by row. The pixels go at once into
    /// what the producer keeps; the frames that follow write the rectangle's rows to
    /// the device, at most the bound a frame, and every view draws them.
    ///
    /// A write is a request, not a snapshot: a row a frame writes holds the
    /// producer's pixels as they are at that frame. So a later write to the same
    /// texels supersedes an earlier one before the earlier is uploaded, and the
    /// device ends with the producer's pixels.
    ///
    /// # Panics
    /// When no producer registered the array, the layer or the rectangle is outside
    /// it, `rgba` is not the rectangle's pixels, a row is past the bound, or the
    /// producer keeps no whole layer.
    pub fn write_layer(&mut self, name: &'static str, layer: u32, rect: [u32; 4], rgba: &[u8]) {
        self.write_level::<false>(name, layer, 0, rect, rgba);
    }

    /// Writes one allocated mip level, subject to the same bounds and replay
    /// rules as [`Self::write_layer`]. Refuses a level outside the array.
    #[inline(never)]
    pub fn write_layer_mip(
        &mut self,
        name: &'static str,
        layer: u32,
        mip: u32,
        rect: [u32; 4],
        rgba: &[u8],
    ) {
        self.write_level::<true>(name, layer, mip, rect, rgba);
    }

    fn write_level<const MIPS: bool>(
        &mut self,
        name: &'static str,
        layer: u32,
        mip: u32,
        rect: [u32; 4],
        rgba: &[u8],
    ) {
        let [x, y, width, height] = rect;
        let found = self.slots.iter().enumerate().find_map(|(slot, s)| {
            let array = s.registered.arrays.iter().position(|a| a.name == name);
            array.map(|array| (slot, array))
        });
        let refuse = || crate::refusal::layer_write(name, layer, x, y, width, height, rgba.len());
        let Some((slot, array)) = found else { refuse() };
        let s = &mut self.slots[slot];
        let a = &mut s.registered.arrays[array];
        if MIPS && mip >= a.levels {
            refuse();
        }
        let (size, mip_offset) = if MIPS { a.mip(mip) } else { (a.size, 0) };
        let inside = |at: u32, len: u32, side: u32| {
            len > 0 && at.checked_add(len).is_some_and(|end| end <= side)
        };
        let (bw, bh) = a.format.block_size();
        let bpb = a.format.bytes_per_block() as usize;
        let pitch = a.format.row_bytes(width) as usize;
        let block_rows = a.format.block_rows(height) as usize;
        let aligned = bw == 1
            || (x.is_multiple_of(bw)
                && y.is_multiple_of(bh)
                && (width.is_multiple_of(bw) || x.checked_add(width) == Some(size[0]))
                && (height.is_multiple_of(bh) || y.checked_add(height) == Some(size[1])));
        if !(layer < a.layers
            && inside(x, width, size[0])
            && inside(y, height, size[1])
            && aligned
            && rgba.len() == pitch * block_rows
            && pitch <= self.gpu.bound as usize)
        {
            refuse();
        }
        let binding = a.binding;
        let mip_stride = a.format.row_bytes(size[0]) as usize;
        let x_bytes = (x / bw) as usize * bpb;
        let y_blk = (y / bh) as usize;
        let pixels = s.producer.layer(binding, layer);
        if pixels.len() != (a.length)(a) {
            crate::refusal::layer_array(name, a.layers, size[0], size[1]);
        }
        for (row, from) in rgba.chunks_exact(pitch).enumerate() {
            let at = mip_offset + (y_blk + row) * mip_stride + x_bytes;
            pixels[at..at + pitch].copy_from_slice(from);
        }
        let (slot, array) = (slot as u32, array as u32);
        let write = LayerWrite {
            slot,
            array,
            layer,
            mip,
            rect,
            row: 0,
        };
        #[cfg(debug_assertions)]
        {
            self.last_picture_writer = Some(slot);
        }
        self.gpu.writes.push(write);
        self.epoch += 1;
    }

    /// The frame that writes rows of the layers asked for and draws nothing: what
    /// does not exist yet is made first, then rows up to the bound, in the order
    /// asked, as a drawn frame writes them. Empty when no row waits. A host
    /// submits it in order with the frames it draws.
    pub fn upload(&mut self) -> Frame {
        let mut w = Writer::default();
        if self.writing() {
            let prepare = match self.post {
                Some((_, hooks)) => hooks.prepare_upload,
                None => self.plain.expect("add the renderer's post producer").upload,
            };
            prepare(self, &mut w);
            if let Some(write) = self.gpu.layer_write {
                write(self, &mut w);
            }
        }
        Frame {
            commands: w.commands,
            bytes: w.bytes,
        }
    }

    pub(crate) fn prepare_upload<const MULTI: bool>(&mut self, w: &mut Writer) {
        self.gpu.prepare::<MULTI>(
            w,
            &mut self.poses,
            &mut self.slots,
            self.pixel.as_deref_mut(),
        );
    }

    /// Whether rows of layers are asked for and not yet in a frame.
    pub fn writing(&self) -> bool {
        self.gpu.external || !self.gpu.writes.is_empty()
    }

    /// The writes the queue of layer writes has room for, for a check that it does
    /// not grow once warm.
    #[doc(hidden)]
    pub fn layer_queue_capacity(&self) -> usize {
        self.gpu.writes.capacity()
    }
}
