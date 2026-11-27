use crate::{catalog::ROLES, support::Field};
use exact_core::{CoreFault, SlotId, Turn};
use exact_plan::Value;

pub(super) fn publish(
    field: Field,
    turn: &mut Turn<'_>,
    names: &mut exact_core::scene_names::Names,
    id: SlotId,
    value: Option<&Value>,
) -> Result<(), CoreFault> {
    use exact_core::scene_delta::Operand;
    let value = match value {
        Some(Value::Number(n)) if matches!(field, Field::Heading) && valid_level(*n) => {
            Some(Operand::Level(*n as u32))
        }
        Some(Value::Bool(b)) => Some(Operand::Bool(*b)),
        Some(Value::Number(n)) => Some(Operand::Number(*n)),
        Some(v) => Some(Operand::Text(v.as_str().ok_or(CoreFault::TypeMismatch)?)),
        None => None,
    };
    field.publish(turn, names, id, value, ROLES)
}
pub(super) fn valid_level(n: f64) -> bool {
    let [min, max] = crate::catalog::HEADING_LEVEL;
    n.fract() == 0. && (f64::from(min)..=f64::from(max)).contains(&n)
}

pub(super) fn repeated(
    field: Field,
    turn: &mut Turn<'_>,
    node: SlotId,
    value: Option<&Value>,
) -> Result<(), CoreFault> {
    publish(field, turn, &mut Default::default(), node, value)
}
