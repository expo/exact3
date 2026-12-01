//! The native host's offscreen target and its sealed shaders.
use super::*;

fn name(properties: &vk::PhysicalDeviceProperties) -> String {
    properties
        .device_name_as_c_str()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl VulkanAdapter {
    pub fn name(&self) -> String {
        name(self.properties())
    }
}

impl VulkanDevice {
    /// Attaches a view's RGBA8 render target without a window system. Its last texture
    /// remains the picture. Resizing the view replaces this extent between frames.
    pub fn offscreen_target(&mut self, id: SurfaceId, size: Size) -> Result<(), String> {
        self.surface_live()?;
        let limit = self.cx.properties.limits.max_image_dimension2_d;
        if size.width == 0 || size.height == 0 || size.width.max(size.height) > limit {
            return Err(format!(
                "invalid offscreen extent {size:?}; fix: use positive sides up to {limit} pixels"
            ));
        }
        if self.surfaces.contains_key(&id.0) {
            return Err("view has a native surface; fix: detach it first".into());
        }
        self.offscreen.insert(id.0, size);
        self.table.attach(id);
        Ok(())
    }

    /// Safe registration from bytes. The separately recorded seals cover the validator's
    /// output and all reflected fields. A build may also pin its own complete baked manifest.
    pub fn register_manifest(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.register(Self::validated_manifest(bytes)?)
    }

    /// The bundle admission the host can read before it commits to this executor.
    pub fn check_manifest(bytes: &[u8]) -> Result<(), String> {
        Self::validated_manifest(bytes).map(drop)
    }

    fn validated_manifest(bytes: &[u8]) -> Result<Vec<BakedVulkanShader>, String> {
        let entries = exact_gpu_manifest::decode_vulkan_manifest(bytes).map_err(|why| {
            if why.contains("fix: ") {
                why
            } else {
                format!("{why}; fix: give the game its Vulkan shader bundle")
            }
        })?;
        let hex = |digest: [u8; 32]| digest.map(|b| format!("{b:02x}")).concat();
        let pinned = option_env!("EXACT_VULKAN_MANIFEST_SHA256")
            .is_some_and(|pin| pin == hex(exact_gpu_manifest::sha256(bytes)));
        if !pinned {
            let baked = include_str!("../baked-shaders.txt");
            for entry in &entries {
                let seal = hex(entry.manifest_sha256);
                if !baked.lines().any(|known| known == seal) {
                    return Err(format!(
                        "Vulkan shader {seal} is outside this build's validated set; fix: build with EXACT_VULKAN_MANIFEST_SHA256 set to the digest of the manifest from the shader bake"
                    ));
                }
            }
        }
        Ok(entries)
    }

    pub fn device_type(&self) -> PhysicalDeviceType {
        self.cx.properties.device_type
    }

    pub fn name(&self) -> String {
        name(&self.cx.properties)
    }

    pub fn is_lost(&self) -> bool {
        self.loss.is_some()
    }

    /// Ends the current generation at the host's request, using the normal closure rules.
    pub fn lose_device(&mut self) {
        self.lose("the host released this Vulkan generation; fix: recover and rebuild".into());
    }

    /// A frame's present fault follows older work. Its host waits for that fault before
    /// reporting the outcome of that frame.
    pub fn awaits_present_fault(&self, id: SubmissionId) -> bool {
        self.faults
            .iter()
            .any(|(_, submission, _)| *submission == id)
    }
}
