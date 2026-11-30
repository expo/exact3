use crate::{
    origin::{store_reason, visit_primaries},
    storage::order_prefix,
    Engine,
};
use exact_collection_api::{
    origin::{OriginPort, OriginRefusal, OriginWindow},
    Collection, Cut, Located, Presented, Run,
};
use exact_store_api::{Bound, Range, Store};

impl<S: Store> Engine<'_, S> {
    pub(crate) fn read_origin(
        &self,
        from: &Cut,
        reverse: bool,
        limit: usize,
    ) -> Result<OriginWindow, OriginRefusal> {
        let origin = self.selected_origin()?;
        let head = OriginPort::head(self)?;
        let rows = origin.checked(read_run(
            &self.store,
            origin.collection,
            head.seq,
            from,
            reverse,
            limit,
        ))?;
        Ok(OriginWindow { head, rows })
    }
}

fn read_run(
    store: &impl Store,
    collection: &Collection<'_>,
    seq: u64,
    from: &Cut,
    reverse: bool,
    limit: usize,
) -> Result<Run, OriginRefusal> {
    use OriginRefusal::Damaged;
    let cut = collection
        .cut_key(&[], from)
        .map_err(OriginRefusal::InvalidWindow)?;
    let family = order_prefix(collection.id, &[], 0);
    let at = [family.as_slice(), &cut].concat();
    let (lo, hi) = if reverse {
        ([family.as_slice(), &[0]].concat(), at)
    } else {
        (at, [family.as_slice(), &[2]].concat())
    };
    let mut positions = Vec::new();
    let mut bad_locator = false;
    store
        .range(
            Range {
                lo: Bound::Included(&lo),
                hi: Bound::Excluded(&hi),
                limit,
                reverse,
            },
            &mut |key, value| {
                if !value.is_empty() {
                    bad_locator = true;
                    return false;
                }
                positions.push(key[family.len()..].to_vec());
                true
            },
        )
        .map_err(store_reason)?;
    if bad_locator {
        return Err(Damaged);
    }

    let mut rows = Vec::new();
    let mut positions = positions.into_iter();
    visit_primaries(store, collection, seq, from, reverse, limit, |row| {
        let position = collection
            .position_key(&row.position)
            .map_err(|_| Damaged)?;
        if positions.next().as_ref() != Some(&position) {
            return Err(Damaged);
        }
        rows.push(Presented {
            at: Located {
                identity: row.identity,
                position: row.position,
            },
            row: row.body,
        });
        Ok(())
    })?;
    if positions.next().is_some() {
        return Err(Damaged);
    }
    if reverse {
        rows.reverse();
    }
    Ok(rows)
}
