use super::{PageAck, PageCommit, PageRefusal, Refusal};
use exact_collection::Checkpoint;

pub(super) enum Advance {
    Retry(Checkpoint),
    Stage(Checkpoint),
}

/// The seeds of admission's checks (tests only).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AdmitSeed {
    #[default]
    None,
    /// A page one that names no load is a retry by its rows alone.
    RetryByRows,
    /// An earlier page of a staged reload is refused before the store's receipt check.
    RefuseStaged,
}

/// Admit `input` after the saved checkpoint and name the load it belongs to. Page one with
/// no load after a complete load is the next load's: the store stages it in its own space
/// and the final page publishes it, so the complete load is read whole until then.
///
/// A retry is the saved page posted again with its rows; a page one that names no load
/// is one only with its next flag too, so a complete page one that now names a next page
/// starts the next load. An earlier page of a reload
/// still staging is passed on as itself: the store acknowledges it by the receipt the
/// page left, with nothing written, or refuses it.
pub(super) fn advance(
    saved: Option<Checkpoint>,
    input: &PageCommit,
    live: bool,
    #[cfg(test)] seed: AdmitSeed,
) -> Result<Advance, PageRefusal> {
    let reload = input.page == 1 && input.load_id.is_none();
    let id = match saved {
        None if reload => 1,
        None => return Err(Refusal::StatePrecondition.into()),
        Some(saved) => {
            let same_load = input.load_id == Some(saved.id);
            let first = input.page == 1 && (input.load_id.is_none() || same_load);
            let retry = saved.page == input.page && (same_load || first);
            let same_next = input.load_id.is_some() || saved.next != input.final_page;
            #[cfg(test)]
            let same_next = same_next || seed == AdmitSeed::RetryByRows;
            if retry && same_next && saved.matches_rows(&input.rows)? {
                return Ok(Advance::Retry(saved));
            }
            if retry && (same_load || live && saved.next) {
                return Err(PageRefusal::DifferentRows);
            }
            let follows = saved.page.checked_add(1) == Some(input.page);
            let staged = same_load && saved.next && saved.id > 1 && input.page < saved.page;
            #[cfg(test)]
            let staged = staged && seed != AdmitSeed::RefuseStaged;
            match saved.next {
                false if reload => saved.id.checked_add(1).ok_or(Refusal::Exhausted)?,
                true if first && !live || same_load && live && follows || staged => saved.id,
                _ => return Err(Refusal::StatePrecondition.into()),
            }
        }
    };
    if input.final_page != input.next_token.is_none() {
        return Err(Refusal::WrongPage.into());
    }
    Ok(Advance::Stage(Checkpoint::new(
        id,
        input.page,
        !input.final_page,
        [0; 32], // Staging derives the digest from the submitted rows.
    )))
}

pub(super) fn ack(saved: Checkpoint, seq: u64) -> PageAck {
    PageAck {
        head: super::head(seq),
        load_id: saved.id,
        page: saved.page,
        final_page: !saved.next,
    }
}
