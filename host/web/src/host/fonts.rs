//! The plan's declared fonts (LLP 1019): the faces, their CSS family names
//! and the catalog the glue loads before first paint.

use super::*;

/// One declared face, under the family name the host's CSS uses
/// (`ExactPlanStack<i>`); the JS target declares the same (LLP 1071 §7).
pub struct FontFace {
    /// The CSS family: `ExactPlanStack<stack index>`.
    pub family: String,
    /// The family's declared name, which canvas text names (LLP 1056 D8).
    pub declared: String,
    /// The face's file, relative to the app.
    pub source: String,
    /// Its weights, low and high; one weight is both (LLP 1019 D2).
    pub weight: [u16; 2],
    /// Its widths in tenths of a percent, low and high.
    pub stretch: [u16; 2],
    /// Whether it is italic.
    pub italic: bool,
}

impl FontFace {
    /// `@font-face`'s `font-weight` descriptor: one weight, or a range.
    pub fn weight_css(&self) -> String {
        match self.weight {
            [low, high] if low == high => low.to_string(),
            [low, high] => format!("{low} {high}"),
        }
    }

    /// `@font-face`'s `font-stretch` descriptor: one width, or a range.
    pub fn stretch_css(&self) -> String {
        let percent = |tenths: u16| format!("{}%", exact_num::Shortest(f64::from(tenths) / 10.0));
        match self.stretch {
            [low, high] if low == high => percent(low),
            [low, high] => format!("{} {}", percent(low), percent(high)),
        }
    }
}

pub(super) fn font_names(plan: &Plan) -> Vec<String> {
    crate::css::font_family_names(plan)
}

pub(super) fn font_names_for_runner<D: DataSource>(runner: &Runner<D>) -> Vec<String> {
    let mut names = font_names(runner.plan());
    names.extend(
        runner
            .runtime_font_stacks()
            .iter()
            .map(|list| crate::css::runtime_font_family(list)),
    );
    names
}

/// `bytes` as a decoded, validated plan: the one a font query just decoded
/// when the bytes are the same, else decoded now.

/// The plan's declared faces, in stack order.
pub fn font_faces(plan: &Plan) -> Vec<FontFace> {
    let mut out = Vec::new();
    for (i, family) in plan.families.iter().enumerate() {
        let name = crate::css::font_alias(plan, exact_plan::FamiliesId(i as u32));
        for face_id in family.faces.iter() {
            let face = plan.face(face_id);
            out.push(FontFace {
                family: name.clone(),
                declared: plan.str(family.name).to_string(),
                source: plan.str(face.source).to_string(),
                weight: [face.weight, face.weight_max],
                stretch: [face.stretch_min, face.stretch_max],
                italic: face.italic,
            });
        }
    }
    out
}
