#![forbid(unsafe_code)]
//! The plan-facing door for declared data modules (LLP 1189 E2).
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, Failure, Host};
use exact_plan::Items;

pub struct Bridge;
/// A window borrowed by one module call. An escaped iterator owns its window.
pub struct Cursor<'a> {
    realm: &'a mut Realm,
    rows: Items,
    row: Shape,
}
impl Bridge {
    pub fn register_shape(realm: &mut Realm, shape: &Shape) -> Result<(), Failure> {
        realm.register_shape(shape)
    }
    pub fn push_cursor<'a>(
        realm: &'a mut Realm,
        rows: Items,
        row_shape: &Shape,
    ) -> Result<Cursor<'a>, Failure> {
        if !matches!(row_shape, Shape::Record(_)) {
            return Err(exact_js_vm_api::Refusal::new(
                "Shape",
                "a cursor requires a record row shape",
            )
            .into());
        }
        Self::register_shape(realm, row_shape)?;
        Ok(Cursor {
            realm,
            rows,
            row: row_shape.clone(),
        })
    }
}
impl Cursor<'_> {
    pub fn call(self, export: &str, answer: &Shape, host: &mut dyn Host) -> CallOutcome {
        self.realm
            .start_cursor_call(export, self.rows, &self.row, answer, host)
    }
}
