//! Re-exported from [`exact_plan_analysis::viewport`] plus the runner-only kernel [`Geometry`].
use exact_plan::Value;
pub use exact_plan_analysis::viewport::*;

/// The kernel environment last published to viewport readers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Geometry {
    pub insets: [f32; 4],
    pub segments: Vec<exact_kernel::Rect>,
    pub cols: u8,
    pub rows: u8,
}

impl Geometry {
    pub fn of(kernel: &exact_kernel::Kernel) -> Self {
        let env = kernel.env();
        Self {
            insets: [env.top, env.right, env.bottom, env.left],
            segments: env.segments,
            cols: env.cols,
            rows: env.rows,
        }
    }

    pub fn restore(&self, kernel: &mut exact_kernel::Kernel) {
        let [top, right, bottom, left] = self.insets;
        let env = kernel.env().with_insets(top, right, bottom, left);
        let _ = kernel.set_env(env);
        let _ = kernel.set_segments(self.cols, self.rows, self.segments.clone());
    }

    pub fn field(
        &self,
        plan: &exact_plan::Plan,
        ty: exact_plan::TypesId,
        name: &str,
        viewport: Viewport,
    ) -> Result<Option<Value>, crate::DataError> {
        if let Some(i) = [
            "safeAreaTop",
            "safeAreaRight",
            "safeAreaBottom",
            "safeAreaLeft",
        ]
        .iter()
        .position(|n| *n == name)
        {
            return Ok(Some(Value::Number(self.insets[i] as f64)));
        }
        if name != "segments" {
            return Ok(None);
        }
        let list = plan.type_(ty);
        let record = list
            .elem
            .map(|t| plan.type_(t))
            .filter(|t| {
                list.kind == exact_plan::TypeKind::List && t.kind == exact_plan::TypeKind::Record
            })
            .ok_or_else(|| {
                crate::DataError::Unavailable(
                    "exactViewport.segments needs a list of rectangle records".into(),
                )
            })?;
        let fields = record
            .fields
            .iter()
            .map(|f| {
                let field = plan.field(f);
                let name = plan.str(field.name);
                ["x", "y", "width", "height"]
                    .iter()
                    .position(|n| *n == name)
                    .filter(|_| plan.type_(field.ty).kind == exact_plan::TypeKind::Number)
                    .ok_or_else(|| {
                        crate::DataError::Unavailable(format!(
                            "exactViewport.segments has no numeric field `{name}`"
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let rect = |[x, y, w, h]: [f64; 4]| {
            let values = [x, y, w, h];
            Value::record(fields.iter().map(|i| Value::Number(values[*i])).collect())
        };
        let values = if viewport.fold.cols == 1 && viewport.fold.rows == 1 {
            vec![rect([0.0, 0.0, viewport.width, viewport.height])]
        } else {
            self.segments
                .iter()
                .map(|r| rect([r.x as f64, r.y as f64, r.width as f64, r.height as f64]))
                .collect()
        };
        Ok(Some(Value::list(values)))
    }
}
