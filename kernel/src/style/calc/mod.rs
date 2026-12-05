pub use exact_style_api::css::calc::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_calculations_own_entries_and_release_their_index_keys() {
        let env = Env::default();
        let detached = Dimension::parse_calc("min(17px, 53%)").unwrap();
        let Dimension::Compare(comparison) = detached.clone() else {
            unreachable!()
        };
        let id = comparison.identity();
        let mut released = Vec::new();
        // The lowering test uses 51%; these keys must have no other live owners.
        for i in 0..200_000 {
            let Dimension::Compare(c) = Dimension::parse_calc(&format!("min({i}px, 54%)")).unwrap()
            else {
                unreachable!()
            };
            released.push(c.identity());
        }
        let table = TABLE.lock().unwrap();
        assert!(released.into_iter().all(|id| table.get(id).is_none()));
        assert!(table.get(id).is_some());
        drop(table);
        assert_eq!(detached.at_basis(&env, 100.), 17.);
        drop(detached);
        assert_eq!(comparison.value(&env, Some(100.)), Some(17.));
        let key = comparison.0.key.clone();
        drop(comparison);
        let table = TABLE.lock().unwrap();
        assert!(table.get(id).is_none());
        assert!(!table.contains(&key));
    }

    #[test]
    fn canonical_css_enforces_tree_limits_and_bounds_parsing() {
        let nested = |depth| {
            let mut text = "1%".to_string();
            for _ in 0..depth {
                text = format!("clamp(none, {text}, none)");
            }
            text
        };
        assert!(Comparison::from_css(&nested(MAX_DEPTH)).is_some());
        assert!(Comparison::from_css(&nested(MAX_DEPTH + 1)).is_none());
        for count in [MAX_VALUES, MAX_VALUES + 1] {
            let args = (0..count)
                .map(|i| format!("{i}%"))
                .collect::<Vec<_>>()
                .join(", ");
            assert_eq!(
                Comparison::from_css(&format!("min({args})")).is_some(),
                count == MAX_VALUES
            );
        }
        // Redundant functions and sums simplify away, but parsing them is bounded too.
        let too_deep = format!(
            "{}min(12px, 57%){}",
            "calc(".repeat(wire::MAX_LEVELS),
            ")".repeat(wire::MAX_LEVELS)
        );
        assert!(Comparison::from_css(&too_deep).is_none());
        let too_many = format!("calc({}min(12px, 57%))", "1px + ".repeat(wire::MAX_NODES));
        assert!(Comparison::from_css(&too_many).is_none());
    }
}
