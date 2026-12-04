//! The decoder of a plan with a keyed region fed by a fetched list (LLP 1190 C9.2): asked by
//! the resource whose list it decodes, it names the places that differ from the held one.
use super::*;

/// `link` for such a plan. Its reply is the declared sources' own, and where the held value
/// is a list in an option, and the type a list, its answer is that reply in a record beside
/// the list of the places at which it does not share the held list's element, in order,
/// every place past the held length among them. A reply that is the held list itself
/// answers without a record.
pub const fn listing(link: FetchLink) -> FetchLink {
    FetchLink { reply, ..link }
}

fn reply(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    let asked = match held {
        Some(Value::Option(Some(held))) if plan.type_(ty).kind == exact_plan::TypeKind::List => {
            Some(&**held)
        }
        _ => None,
    };
    let value = super::reply(plan, row, ty, body, asked.or(held))?;
    let (Some(Value::List(kept)), Value::List(items)) = (asked, &value) else {
        return Some(value);
    };
    if exact_plan::Items::ptr_eq(items, kept) {
        return Some(value);
    }
    // Match surviving pointer-identical runs between `kept` and `items` in one pass.
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    let mut places: Vec<Value> = Vec::new();
    let mut skipped: Vec<usize> = Vec::new();
    let mut push_run = |old_i: usize, new_i: usize| {
        if let Some(last) = runs.last_mut() {
            if last.0 + last.2 == old_i && last.1 + last.2 == new_i {
                last.2 += 1;
                return;
            }
        }
        runs.push((old_i, new_i, 1));
    };
    let (mut old, mut new) = (0usize, 0usize);
    while new < items.len() {
        if old < kept.len() && select::identical(&items[new], &kept[old]) {
            push_run(old, new);
            old += 1;
            new += 1;
        } else if old + 1 < kept.len() && select::identical(&items[new], &kept[old + 1]) {
            if skipped.len() < 16 {
                skipped.push(old);
            }
            push_run(old + 1, new);
            old += 2;
            new += 1;
        } else if old < kept.len()
            && new + 1 < items.len()
            && select::identical(&items[new + 1], &kept[old])
        {
            if let Some(pos) = skipped
                .iter()
                .position(|&s| select::identical(&items[new], &kept[s]))
            {
                let s = skipped.swap_remove(pos);
                push_run(s, new);
            } else {
                places.push(Value::Number(new as f64));
            }
            new += 1;
        } else if let Some(pos) = skipped
            .iter()
            .position(|&s| select::identical(&items[new], &kept[s]))
        {
            let s = skipped.swap_remove(pos);
            push_run(s, new);
            new += 1;
        } else {
            places.push(Value::Number(new as f64));
            if old < kept.len() {
                if skipped.len() < 16 {
                    skipped.push(old);
                }
                old += 1;
            }
            new += 1;
        }
    }
    let in_place = items.len() == kept.len() && runs.iter().all(|&(o, n, _)| o == n);
    if in_place {
        Some(Value::record(vec![value, Value::list(places)]))
    } else {
        let mut flat = Vec::with_capacity(runs.len() * 3);
        for (o, n, l) in runs {
            flat.push(Value::Number(o as f64));
            flat.push(Value::Number(n as f64));
            flat.push(Value::Number(l as f64));
        }
        Some(Value::record(vec![
            value,
            Value::list(places),
            Value::list(flat),
        ]))
    }
}
