//! Intern and resolve CSS math and environment length expressions (`min()`,
//! `max()`, `clamp()`, `env()`) using `exact_kernel`'s parsed `Dimension` trees.
use exact_core::layout_seam::LayoutDriver;
use exact_core_layout::math::{
    AuthoredPercentage, CalcExpression, CalcFunction, CalcId, CalcOperator, CalcValue, LengthValue,
};
use exact_kernel_style::style::{
    calc::{EnvTerm, Node, Unit},
    Dimension, Env,
};
use std::sync::{LazyLock, Mutex, Once};

static SEGMENTS_LINKED: Once = Once::new();

pub(super) fn link_segments() {
    SEGMENTS_LINKED.call_once(exact_kernel_style::style::link_segments);
}

static TABLE: LazyLock<Mutex<Vec<Dimension>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub(super) fn intern(dim: Dimension) -> u32 {
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = table.iter().position(|existing| existing == &dim) {
        return (pos + 1) as u32;
    }
    table.push(dim);
    table.len() as u32
}

#[allow(dead_code)]
pub fn dimension(id: u32) -> Option<Dimension> {
    let table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    table.get(id.checked_sub(1)? as usize).cloned()
}

pub fn attach(driver: Box<dyn LayoutDriver>) -> Result<Box<dyn LayoutDriver>, String> {
    exact_core_layout::with_math(driver, resolve)
}

#[allow(dead_code)]
pub fn driver_all() -> Box<dyn LayoutDriver> {
    attach(exact_core_layout::driver_all_without_inline())
        .expect("CoreLayoutDriver accepts math resolver")
}

#[allow(dead_code)]
pub fn driver_terminal() -> Box<dyn LayoutDriver> {
    attach(exact_core_layout::driver_terminal()).expect("CoreLayoutDriver accepts math resolver")
}

fn resolve(
    id: u32,
    safe: [f32; 4],
    vp: [f32; 2],
    signed: bool,
    intern_calc: &mut dyn FnMut(CalcValue) -> CalcId,
) -> Option<LengthValue> {
    let dim = {
        let table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
        table.get(id.checked_sub(1)? as usize)?.clone()
    };
    let mut env = Env::new(safe[0], safe[1], safe[2], safe[3]);
    env.viewport_width = vp[0];
    env.viewport_height = vp[1];
    eval_dimension(&dim, &env, signed, intern_calc)
}

fn clamp_px(v: f32, signed: bool) -> Option<LengthValue> {
    if !v.is_finite() {
        return None;
    }
    Some(LengthValue::Px(if signed { v } else { v.max(0.0) }))
}

fn eval_dimension(
    dim: &Dimension,
    env: &Env,
    signed: bool,
    intern_calc: &mut dyn FnMut(CalcValue) -> CalcId,
) -> Option<LengthValue> {
    match dim {
        Dimension::Auto => Some(LengthValue::Auto),
        Dimension::Points(v) => clamp_px(*v, signed),
        Dimension::Percent(p) => {
            let bp = (f64::from(*p) * 100.0).round() as i32;
            if (f64::from(bp) / 100.0) as f32 == *p {
                Some(LengthValue::AuthoredPercent(
                    AuthoredPercentage::from_basis_points(bp),
                ))
            } else {
                Some(LengthValue::Percent(*p / 100.0))
            }
        }
        Dimension::Calc(p, v) => {
            let expr = CalcExpression {
                px: f64::from(*v),
                fraction: f64::from(*p) / 100.0,
                percent: AuthoredPercentage::from_basis_points(0),
            };
            let val = if signed {
                CalcValue::Linear(expr)
            } else {
                CalcValue::compare(
                    CalcFunction::Max,
                    vec![
                        CalcValue::Linear(CalcExpression::default()),
                        CalcValue::Linear(expr),
                    ],
                )
                .ok()?
            };
            Some(LengthValue::Calc(intern_calc(val)))
        }
        Dimension::Env(edge, plus) => clamp_px(env.inset(*edge) + *plus, signed),
        Dimension::Region(region, edge, plus) => {
            clamp_px(env.region_inset(*region, *edge) + *plus, signed)
        }
        Dimension::Segment(var, x, y, plus) => {
            let rect = env.segment(*x, *y)?;
            clamp_px(var.of(rect) + *plus, signed)
        }
        Dimension::Viewport(unit, n) => clamp_px(unit.basis(env) * *n / 100.0, signed),
        Dimension::Compare(comp) => {
            if let Some(tree) = comp.node() {
                let calc = node_to_calc(tree, env)?;
                if !calc.reads_basis() {
                    let v = comp.value(env, None)?;
                    return clamp_px(v, signed);
                }
                let val = if signed {
                    calc
                } else {
                    CalcValue::compare(
                        CalcFunction::Max,
                        vec![CalcValue::Linear(CalcExpression::default()), calc],
                    )
                    .ok()?
                };
                Some(LengthValue::Calc(intern_calc(val)))
            } else {
                let sub = comp.resolve_substituted(env)?;
                eval_dimension(&sub, env, signed, intern_calc)
            }
        }
    }
}

fn linear_px(px: f64) -> CalcValue {
    CalcValue::Linear(CalcExpression {
        px,
        fraction: 0.0,
        percent: AuthoredPercentage::from_basis_points(0),
    })
}

fn node_to_calc(node: &Node, env: &Env) -> Option<CalcValue> {
    match node {
        Node::Value(v, Unit::Px) => Some(linear_px(*v)),
        Node::Value(v, Unit::Percent) => Some(CalcValue::Linear(CalcExpression {
            px: 0.0,
            fraction: *v / 100.0,
            percent: AuthoredPercentage::from_basis_points(0),
        })),
        Node::Value(v, Unit::Number) => Some(CalcValue::Number(*v)),
        Node::Value(v, Unit::Viewport(u)) => Some(linear_px(f64::from(u.basis(env)) * *v / 100.0)),
        Node::Value(v, Unit::Rem) => Some(linear_px(f64::from(env.root_font_size) * *v)),
        Node::Env(term) => {
            let px = match *term {
                EnvTerm::Inset(edge) => f64::from(env.inset(edge)),
                EnvTerm::Region(region, edge) => f64::from(env.region_inset(region, edge)),
                EnvTerm::Segment(var, x, y) => f64::from(var.of(env.segment(x, y)?)),
                EnvTerm::TitleBar(var) => f64::from(env.titlebar(var)?),
                EnvTerm::Local(edge) => f64::from(env.root_inset(edge)),
            };
            Some(linear_px(px))
        }
        Node::Sum(children) => {
            let mut iter = children.iter();
            let mut acc = node_to_calc(iter.next()?, env)?;
            for c in iter {
                let rhs = node_to_calc(c, env)?;
                acc = CalcValue::binary(CalcOperator::Add, acc, rhs).ok()?;
            }
            Some(acc)
        }
        Node::Product(children) => {
            let mut iter = children.iter();
            let mut acc = node_to_calc(iter.next()?, env)?;
            for c in iter {
                let rhs = node_to_calc(c, env)?;
                acc = CalcValue::binary(CalcOperator::Multiply, acc, rhs).ok()?;
            }
            Some(acc)
        }
        Node::Negate(inner) => {
            let v = node_to_calc(inner, env)?;
            CalcValue::binary(CalcOperator::Multiply, CalcValue::Number(-1.0), v).ok()
        }
        Node::Invert(inner) => {
            let v = node_to_calc(inner, env)?;
            CalcValue::binary(CalcOperator::Divide, CalcValue::Number(1.0), v).ok()
        }
        Node::Min(children) => {
            let args: Vec<_> = children
                .iter()
                .map(|c| node_to_calc(c, env))
                .collect::<Option<_>>()?;
            CalcValue::compare(CalcFunction::Min, args).ok()
        }
        Node::Max(children) => {
            let args: Vec<_> = children
                .iter()
                .map(|c| node_to_calc(c, env))
                .collect::<Option<_>>()?;
            CalcValue::compare(CalcFunction::Max, args).ok()
        }
        Node::Clamp(c) => {
            let val = node_to_calc(c[1].as_ref()?, env)?;
            match (c[0].as_ref(), c[2].as_ref()) {
                (Some(lo), Some(hi)) => CalcValue::compare(
                    CalcFunction::Clamp,
                    vec![node_to_calc(lo, env)?, val, node_to_calc(hi, env)?],
                )
                .ok(),
                (Some(lo), None) => {
                    CalcValue::compare(CalcFunction::Max, vec![node_to_calc(lo, env)?, val]).ok()
                }
                (None, Some(hi)) => {
                    CalcValue::compare(CalcFunction::Min, vec![val, node_to_calc(hi, env)?]).ok()
                }
                (None, None) => Some(val),
            }
        }
    }
}
