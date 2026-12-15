use std::collections::BTreeSet;
/// Generate the optional names from the consumer's single implementation.
pub fn exports(source: &str) -> Result<String, String> {
    let mut lines: Vec<String> = source.lines().map(|l| l.replacen("//!", "//", 1)).collect();
    let mut names = BTreeSet::new();
    for i in 0..lines.len() {
        let Some(rest) = lines[i]
            .strip_prefix("pub unsafe extern \"C\" fn ")
            .or_else(|| lines[i].strip_prefix("pub extern \"C\" fn "))
        else {
            continue;
        };
        let name = rest.split('(').next().unwrap().to_string();
        if !names.insert(name.clone()) {
            return Err(format!("duplicate image export {name}; declare it once"));
        }
        if i == 0 || lines[i - 1] != "#[no_mangle]" {
            return Err(format!(
                "image export {name} has no native export anchor; restore #[no_mangle]"
            ));
        }
        let suffix = name
            .strip_prefix("exact_")
            .ok_or("image export lacks the exact_ prefix")?;
        lines[i - 1] = format!("#[export_name = \"exact_images_{suffix}\"]");
    }
    if names.is_empty() {
        return Err("the image consumer has no exports; restore its implementation".into());
    }
    Ok(lines.join("\n") + "\n")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeded_missing_and_duplicate_native_export_anchors_are_refused() {
        let source = include_str!("../src/snapshot.rs");
        let generated = exports(source).unwrap();
        assert!(generated.contains("exact_images_snapshot_create"));
        assert!(generated.contains("exact_images_snapshot_admits_canvas"));
        let anchor = "#[no_mangle]\npub unsafe extern \"C\" fn exact_snapshot_create";
        assert_eq!(source.matches(anchor).count(), 1);
        let missing = source.replace(anchor, "pub unsafe extern \"C\" fn exact_snapshot_create");
        assert!(exports(&missing)
            .unwrap_err()
            .contains("restore #[no_mangle]"));
        assert!(exports(&(source.to_string() + source))
            .unwrap_err()
            .contains("duplicate image export"));
    }
}
