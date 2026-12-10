use super::*;

/// Excess work a work check must refuse, done inside the path it checks.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Seed {
    #[default]
    None,
    /// A blocked take walks the reader anyway.
    BlockedWalk,
    /// A property-only change is published by a full projection.
    FullProjection,
    /// Scroll resolution reads the target's subtree.
    ChildWalk,
    /// A scroll is judged by the presented scene while a change waits behind it.
    PresentedScroll,
    /// A scroll is judged by the visits of every tab in one order, and not by the selected
    /// tab's stack.
    FlatTabs,
    /// A plan with no tab reads its route declarations to learn that it has none.
    ScannedRoutes,
    /// A scroll against a waiting change projects the live scene though one was kept.
    RepeatedCoverage,
    /// A scroll reads nothing of the rows a waiting change moves.
    BlindCoverage,
    #[cfg(all(exact_native, debug_assertions))]
    RevisitComposition,
    /// A revision built from a delta's rows carries its removals, and a structural one its
    /// records, out of the comparison's order.
    #[cfg(not(exact_native))]
    Unordered,
    /// A revision built from a delta's rows leaves out its last side row.
    #[cfg(not(exact_native))]
    DropRow,
    /// A reply refused at commit drops the publisher's last projection.
    RefusalDropsProjection,
    /// A reply refused at commit forgets the root's place in the published-row index.
    #[cfg(not(exact_native))]
    RefusalForgetsRoot,
    /// A reply to a spent capability drops the publisher's last projection.
    #[cfg(not(exact_native))]
    SpentDropsProjection,
    /// A navigation keeps the URL and entries projected before it.
    StaleRoute,
    /// Back answers Accepted and leaves the router as it was.
    InertBack,
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Compare a revision built from a delta's rows with the one the comparison of a whole
    /// projection with the acknowledged tables builds for the same turn, byte for byte, the
    /// tables updated in place with the projection, and the host numbers installed with the
    /// ones the projection issues from `before`, the numbers held before the take.
    #[cfg(not(exact_native))]
    pub(super) fn compare_publication(
        &mut self,
        held: &exact_scene::Tables,
        before: exact_core::scene_names::NodeNumbers,
        built: Option<&Revision>,
        updated: &exact_scene::Tables,
    ) {
        let session = self.session.as_ref().expect("a booted session");
        let mut numbers = before;
        // The comparison's own projection is the check's work, not the engine's.
        let counted = session.core().table_work().read();
        let projection = self.view.sites.project::<EDITS>(
            &session.style_reader(),
            &self.view.entries,
            &mut numbers,
        );
        session.core().table_work().count(|c| *c = counted);
        let projection = match projection {
            Ok(p) => p,
            Err(e) => {
                return self
                    .tests
                    .check
                    .as_mut()
                    .unwrap()
                    .1
                    .push(format!("projection: {e}"))
            }
        };
        let header = built.map_or_else(Default::default, |r| r.header);
        let compared = publisher::Publisher::compared(header, held, &projection.tables);
        let bytes = |r: Option<&Revision>| {
            r.map(|r| {
                let mut normalized = r.clone();
                normalized.replaces.clear();
                serde_json::to_vec(&normalized).unwrap()
            })
        };
        let (checked, found) = self.tests.check.as_mut().unwrap();
        *checked += 1;
        match compared {
            Err(e) => found.push(format!("comparison: {e}")),
            Ok(compared) if bytes(compared.as_ref()) != bytes(built) => found.push(format!(
                "revision {}: built from rows {built:?}, compared {compared:?}",
                header.revision
            )),
            Ok(_) => {}
        }
        if *updated != projection.tables {
            found.push(format!(
                "revision {}: in place differs from rebuild",
                header.revision
            ));
        }
        if numbers != self.view.numbers {
            found.push(format!(
                "revision {}: host numbers built from rows {:?}, projected {numbers:?}",
                header.revision, self.view.numbers
            ));
        }
    }
}
