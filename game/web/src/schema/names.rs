/// The names a delivery build does not carry, by id (`0x…`, a variant's
/// `0x…/tag`, a paged map's `<owner>/0x…`), with the shape each was found with.
type Names = BTreeMap<String, (&'static str, Option<Shape>)>;

fn key(id: u64) -> String {
    format!("{id:#018x}")
}

/// Adds one name, refusing another name, or another shape, under the same id.
fn put(names: &mut Names, k: String, name: &'static str, s: Option<&Shape>) -> Result<(), String> {
    let (held, was) = names.entry(k.clone()).or_insert((name, None));
    let fix = "fix: give one a distinct #[data(name = \"…\")]";
    if *held != name {
        return Err(format!("`{held}` and `{name}` have one id, {k}; {fix}"));
    }
    match (was.as_ref(), s) {
        (Some(was), Some(s)) if was != s => Err(format!(
            "two types named `{name}` have one id, {k}, and different shapes; {fix}"
        )),
        (None, Some(s)) => {
            *was = Some(s.clone());
            Ok(())
        }
        _ => Ok(()),
    }
}

const MAP: &str = "PagedMap";
const ENTRY: &str = "Entry";

/// Walks a shape under `owner`, the key of the resource or column holding it;
/// `in_map` is the key of the paged map it is inside, if any. Every paged map
/// and its entries share one name and id whatever their keys and values, so a
/// map is keyed by its owner (`<owner>/<map>`, its entry by `<map key>/<entry>`)
/// and checked for one shape there. The bare id keeps its name, marked with a
/// shape no record has, so that no other record may share it; an `Entry` is
/// the map's only inside a `PagedMap`.
fn walk(names: &mut Names, s: &Shape, owner: &str, in_map: Option<&str>) -> Result<(), String> {
    match s {
        Shape::Record(r) if r.name == MAP || (r.name == ENTRY && in_map.is_some()) => {
            let at = format!("{}/{}", in_map.unwrap_or(owner), key(r.id));
            put(names, at.clone(), r.name, Some(s))?;
            put(names, key(r.id), r.name, Some(&Shape::Bool))?;
            let map = if r.name == MAP {
                Some(at.as_str())
            } else {
                in_map
            };
            r.fields
                .iter()
                .try_for_each(|f| walk(names, &f.shape, owner, map))
        }
        Shape::Record(r) => {
            put(names, key(r.id), r.name, Some(s))?;
            r.fields
                .iter()
                .try_for_each(|f| walk(names, &f.shape, owner, in_map))
        }
        Shape::Enum(e) => {
            put(names, key(e.id), e.name, Some(s))?;
            for v in &e.variants {
                put(names, format!("{}/{}", key(e.id), v.tag), v.name, None)?;
                v.fields
                    .iter()
                    .try_for_each(|f| walk(names, &f.shape, owner, in_map))?;
            }
            Ok(())
        }
        Shape::Array(item, _) | Shape::Option(item) | Shape::Seq(item, _) => {
            walk(names, item, owner, in_map)
        }
        _ => Ok(()),
    }
}

/// Every name of the registration, its arguments and its input.
fn sidecar(registration: &Registration, more: &[Shape]) -> Result<Names, String> {
    let mut names = Names::new();
    for list in registration.lists() {
        put(&mut names, key(list.id.0), list.name, None)?;
        for c in list.columns {
            put(&mut names, key(c.id), c.name, None)?;
            if let Some(s) = (c.kind)(64).shape() {
                walk(&mut names, &s, &key(c.id), None)?;
            }
        }
        for l in list.looks {
            put(&mut names, key(l.id), l.name, None)?;
        }
        for r in list.resources {
            put(&mut names, key(r.id), r.name, None)?;
            walk(&mut names, &(r.shape)(), &key(r.id), None)?;
        }
    }
    for (i, shape) in more.iter().enumerate() {
        let owner = if i == 0 { "arguments" } else { "input" };
        walk(&mut names, shape, owner, None)?;
    }
    Ok(names)
}
