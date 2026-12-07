//! Panes (LLP 1183.007 L7): blended materials, drawn in the view's blended
//! phase. A producer told it draws them ([`crate::Solids::panes`]) reaches this
//! module through [`PANES`]; one not told links none of it, nor the phase.

use crate::producer::Solids;
#[cfg(not(exact_baked_shaders))]
use crate::text::shader;
use exact_game_render_core::{Blend, PipelineId, Registrar};

type Declare<M> = fn(&Solids<M>, &mut Registrar<'_>, &mut Vec<PipelineId>, &mut [[usize; 3]; 2]);

/// What a producer given panes reaches: the shader text it adds, with the
/// sun's shadow or not, and its declaration: the blended phase, and a pane's
/// colour pipelines, single and double sided, without the sun's shadow and,
/// with cascades, reading them, where they start set in `at`.
pub(crate) struct Panes<M: crate::producer::models::Mode> {
    pub text: fn(&mut String, bool),
    pub declare: Declare<M>,
}

pub(crate) static PANES: Panes<()> = Panes {
    text: |out, shadowed| {
        #[cfg(not(exact_baked_shaders))]
        {
            out.push_str(shader!("pane.wgsl"));
            if shadowed {
                out.push_str(
                    "@fragment\nfn lit_blended_sun(in: LitOut, @builtin(front_facing) front: bool) \
                     -> @location(0) vec4f {\nreturn lit_pane(in, lit_shade(in, front, \
                     lit_shadow(in, front)));\n}\n",
                );
            }
        }
        #[cfg(exact_baked_shaders)]
        let _ = (out, shadowed);
    },
    declare: |solids, r, pipelines, at| {
        r.back_to_front();
        for (sun, entry) in ["lit_blended", "lit_blended_sun"].into_iter().enumerate() {
            let shadows = solids.shadowed().filter(|_| sun == 1);
            if sun == 1 && shadows.is_none() {
                break;
            }
            at[sun][2] = pipelines.len();
            for kind in 4..6 {
                let mut pipeline = solids.colour(kind, entry).blend(Blend::Alpha);
                pipeline = pipeline.depth_write(false).back_to_front();
                if let Some((shadows, parts)) = shadows {
                    pipeline = (parts.read)(pipeline, &shadows);
                }
                pipelines.push(r.pipeline(pipeline));
            }
        }
    },
};
impl<M: crate::producer::models::Moving> Panes<M> {
    pub(crate) const VALUE: Self = Self {
        text: |out, shadowed| {
            #[cfg(not(exact_baked_shaders))]
            {
                out.push_str(shader!("pane.wgsl"));
                if shadowed {
                    out.push_str(
                        "@fragment\nfn lit_blended_sun(in: LitOut, @builtin(front_facing) front: bool) \
                         -> @location(0) vec4f {\nreturn lit_pane(in, lit_shade(in, front, \
                         lit_shadow(in, front)));\n}\n",
                    );
                }
            }
            #[cfg(exact_baked_shaders)]
            let _ = (out, shadowed);
        },
        declare: |solids, r, pipelines, at| {
            r.back_to_front();
            for (sun, entry) in ["lit_blended", "lit_blended_sun"].into_iter().enumerate() {
                let shadows = solids.shadowed().filter(|_| sun == 1);
                if sun == 1 && shadows.is_none() {
                    break;
                }
                at[sun][2] = pipelines.len();
                for kind in 4..6 {
                    let mut pipeline = solids.colour(kind, entry).blend(Blend::Alpha);
                    pipeline = pipeline.depth_write(false).back_to_front();
                    if let Some((shadows, parts)) = shadows {
                        pipeline = (parts.read)(pipeline, &shadows);
                    }
                    pipelines.push(r.pipeline(pipeline));
                }
            }
        },
    };
}
