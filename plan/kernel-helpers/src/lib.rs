//! Bounded `exact-kernel`-coupled static plan helpers isolated from
//! `exact-plan-analysis` during `exact-runner` retirement (LLP 1230 D2).

#![forbid(unsafe_code)]

pub mod activation;
pub mod bridge;
pub mod decorations;
pub mod design;
pub mod uses;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_plan_uses_none_and_has_zero_tokens() {
        let plan = exact_plan::Plan::default();
        assert_eq!(uses::uses(&plan), uses::Uses::NONE);
        assert!(design::tokens(&plan).is_empty());
    }

    #[test]
    fn seeded_invalid_decoration_table_is_refused() {
        assert!(decorations::StyleTable::decode("not json").is_err());
        assert!(decorations::StyleTable::decode(r#"{"bad":[1]}"#).is_err());
    }
}
