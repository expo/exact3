use super::{PageAck, PageCommit, PageRefusal, Refusal};
use exact_collection::Checkpoint;

pub(super) enum Advance {
    Retry(Checkpoint),
    Stage(Checkpoint),
}

pub(super) fn advance(
    saved: Option<Checkpoint>,
    input: &PageCommit,
    live: bool,
) -> Result<Advance, PageRefusal> {
    match saved {
        None if input.page == 1 && input.load_id.is_none() => {}
        Some(saved) => {
            let same_load = input.load_id == Some(saved.id);
            let first = input.page == 1 && (input.load_id.is_none() || same_load);
            let retry = saved.page == input.page && (same_load || first);
            if !saved.next && !retry {
                return Err(PageRefusal::ReloadUnsupported);
            }
            if retry && saved.matches_rows(&input.rows)? {
                return Ok(Advance::Retry(saved));
            }
            if retry && (same_load || live && saved.next) {
                return Err(PageRefusal::DifferentRows);
            }
            if !saved.next {
                return Err(PageRefusal::ReloadUnsupported);
            }
            if !(first && !live
                || same_load && live && saved.page.checked_add(1) == Some(input.page))
            {
                return Err(Refusal::StatePrecondition.into());
            }
        }
        None => return Err(Refusal::StatePrecondition.into()),
    }
    if input.final_page != input.next_token.is_none() {
        return Err(Refusal::WrongPage.into());
    }
    Ok(Advance::Stage(Checkpoint::new(
        saved.map_or(1, |saved| saved.id),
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
