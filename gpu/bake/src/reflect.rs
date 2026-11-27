use exact_gpu_device::{
    BindingKind, ShaderBindingReflection, ShaderEntryReflection, ShaderKey, ShaderReflection,
    Stages,
};
use exact_gpu_manifest::sha256;
use naga::{
    AddressSpace, Binding, ImageClass, ImageDimension, Module, ShaderStage, StorageAccess,
    TypeInner,
    proc::Layouter,
    valid::{Capabilities, ModuleInfo, ValidationFlags, Validator},
};

pub(crate) const TRANSLATOR: &str = "naga-30.0.2";

pub(crate) struct Shader {
    pub module: Module,
    pub info: ModuleInfo,
    pub reflection: ShaderReflection,
}

impl Shader {
    pub fn parse(wgsl: &str) -> Result<Self, String> {
        let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.emit_to_string(wgsl))?;
        if let Some((_, constant)) = module.overrides.iter().next() {
            return Err(format!(
                "WGSL override {} is unsupported until pipeline constants are recorded",
                constant.name.as_deref().unwrap_or("<unnamed>")
            ));
        }
        let info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .map_err(|e| e.emit_to_string(wgsl))?;
        let mut layout = Layouter::default();
        layout.update(module.to_ctx()).map_err(|e| e.to_string())?;
        let mut entries = Vec::new();
        for (i, ep) in module.entry_points.iter().enumerate() {
            let stage = match ep.stage {
                ShaderStage::Vertex => Stages::Vertex,
                ShaderStage::Fragment => Stages::Fragment,
                _ => continue,
            };
            let usage = info.get_entry_point(i);
            let mut bindings = Vec::new();
            for (h, var) in module.global_variables.iter() {
                let Some(br) = var.binding else { continue };
                if usage[h].is_empty() {
                    continue;
                }
                let (kind, min_binding_size) =
                    binding_kind(var.space, &module.types[var.ty].inner, layout[var.ty].size)
                        .ok_or_else(|| {
                            format!(
                                "{}: unsupported resource at group {} binding {}",
                                ep.name, br.group, br.binding
                            )
                        })?;
                bindings.push(ShaderBindingReflection {
                    group: br.group,
                    binding: br.binding,
                    visibility: stage,
                    kind,
                    min_binding_size,
                });
            }
            bindings.sort_by_key(|b| (b.group, b.binding));
            let mut vertex_inputs = Vec::new();
            if stage == Stages::Vertex {
                let mut input = |binding: &Option<Binding>| {
                    if let Some(Binding::Location { location, .. }) = binding {
                        vertex_inputs.push(*location);
                    }
                };
                for arg in &ep.function.arguments {
                    input(&arg.binding);
                    if let TypeInner::Struct { members, .. } = &module.types[arg.ty].inner {
                        for member in members {
                            input(&member.binding);
                        }
                    }
                }
                vertex_inputs.sort_unstable();
                vertex_inputs.dedup();
            }
            entries.push(ShaderEntryReflection {
                name: ep.name.clone(),
                stage,
                bindings,
                vertex_inputs,
            });
        }
        let key = ShaderKey(sha256(
            &[
                b"exact-gpu-shader-v1\0",
                TRANSLATOR.as_bytes(),
                b"\0",
                wgsl.as_bytes(),
            ]
            .concat(),
        ));
        Ok(Self {
            module,
            info,
            reflection: ShaderReflection { key, entries },
        })
    }
}

fn binding_kind(space: AddressSpace, ty: &TypeInner, size: u32) -> Option<(BindingKind, u64)> {
    use BindingKind::*;
    Some(match (space, ty) {
        (AddressSpace::Uniform, _) => (Uniform, size.into()),
        (AddressSpace::Storage { access }, _) if access == StorageAccess::LOAD => {
            (StorageRead, size.into())
        }
        (
            AddressSpace::Handle,
            TypeInner::Image {
                dim: ImageDimension::D2,
                arrayed,
                class: ImageClass::Sampled { multi: false, .. },
            },
        ) => (if *arrayed { TextureArray } else { Texture }, 0),
        (
            AddressSpace::Handle,
            TypeInner::Image {
                dim: ImageDimension::D2,
                arrayed: false,
                class: ImageClass::Depth { multi: false },
            },
        ) => (DepthTexture, 0),
        (AddressSpace::Handle, TypeInner::Sampler { comparison }) => (
            if *comparison {
                ComparisonSampler
            } else {
                Sampler
            },
            0,
        ),
        _ => return None,
    })
}

pub fn reflect_wgsl(wgsl: &str) -> Result<(ShaderKey, ShaderReflection), String> {
    let reflection = Shader::parse(wgsl)?.reflection;
    Ok((reflection.key, reflection))
}

pub fn shader_key(wgsl: &str) -> Result<ShaderKey, String> {
    Ok(reflect_wgsl(wgsl)?.0)
}
