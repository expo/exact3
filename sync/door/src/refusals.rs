use exact_collection_api::{origin::StoreWhy, Invalid, Refusal};
use exact_collection_door::OriginRefusal;
use exact_sync_api::{Availability, CallError, Failure, Inadmissible, NotSaved, Written};
use exact_sync_device::Error;

use OriginRefusal::{Damaged, Descriptor, NotOpen, RecoveryRequired, Store};
use StoreWhy::{
    CorrectKeySize, FreeSpaceAndRetry, OpenAsCurrentWriter, ReduceBatch, ReopenStore,
    RestoreIntactStore, RetryWhenAvailable, UseCompatibleBuild,
};

pub(super) fn invalid_write(reason: Invalid) -> OriginRefusal {
    OriginRefusal::InvalidWrite { index: 0, reason }
}

pub(super) fn availability(state: &Availability<Error>) -> Result<(), OriginRefusal> {
    match state {
        Availability::Ready => Ok(()),
        Availability::Opened => Err(NotOpen),
        Availability::Busy => Err(Store(RetryWhenAvailable)),
        Availability::Unsettled => Err(RecoveryRequired),
        Availability::Failed(cause) => Err(failure(cause)),
    }
}

pub(super) fn write(written: &Written<Error>) -> OriginRefusal {
    match written {
        Written::NotSaved(NotSaved::NotAnOperation) => invalid_write(Invalid::Length),
        Written::NotSaved(NotSaved::Full) | Written::NotApplied | Written::Busy => {
            Store(RetryWhenAvailable)
        }
        Written::TooLarge => Store(ReduceBatch),
        Written::InvalidBatch(reason) => batch(*reason),
        Written::StoreFailed(cause) => failure(cause),
        Written::Unavailable(state) => availability(state).expect_err("the writer is unavailable"),
        Written::Saved { .. } | Written::Unsettled { .. } => {
            unreachable!("a saved or held write is not a refusal")
        }
    }
}

fn failure(cause: &Failure<Error>) -> OriginRefusal {
    match cause {
        Failure::Load(error) => device(error),
        Failure::WrongPeer => Store(UseCompatibleBuild),
        Failure::Certify(error) => call(error, |_| Store(UseCompatibleBuild)),
        Failure::Commit(error) => call(error, |impossible| match *impossible {}),
    }
}

fn call<R>(
    error: &CallError<Error, R>,
    refused: impl FnOnce(&R) -> OriginRefusal,
) -> OriginRefusal {
    match error {
        CallError::Busy => Store(RetryWhenAvailable),
        CallError::LostAuthority => Store(OpenAsCurrentWriter),
        CallError::Uncertified => RecoveryRequired,
        CallError::Unknown { .. } => Store(ReopenStore),
        CallError::Store(error) => device(error),
        CallError::Refused(reason) => refused(reason),
        CallError::InvalidBatch(reason) => batch(*reason),
        CallError::TooLarge => Store(ReduceBatch),
    }
}

fn batch(reason: Inadmissible) -> OriginRefusal {
    match reason {
        Inadmissible::EntryLimit | Inadmissible::RowLimit => Store(RetryWhenAvailable),
        Inadmissible::Position { .. }
        | Inadmissible::RelaxedDeviceEdits
        | Inadmissible::RowsWithoutPosition
        | Inadmissible::StrictFrontier
        | Inadmissible::FrontierOrder
        | Inadmissible::MissingHeadOrPosition => Damaged,
    }
}

fn device(error: &Error) -> OriginRefusal {
    match error {
        Error::Collection(reason) => collection(*reason),
        Error::LoadRequired | Error::Repeated(_) => RecoveryRequired,
        Error::Position
        | Error::RecordName
        | Error::Record(_)
        | Error::EntryLimit
        | Error::IncompleteWindow
        | Error::NotesRow
        | Error::InvalidForm => Damaged,
    }
}

fn collection(reason: Refusal) -> OriginRefusal {
    match reason {
        Refusal::WrongSource
        | Refusal::WrongCollection
        | Refusal::WrongShape
        | Refusal::SchemaChanged => Descriptor,
        Refusal::WrongKey => Store(CorrectKeySize),
        Refusal::OversizeBatch(_) => Store(ReduceBatch),
        Refusal::LostAuthority => Store(OpenAsCurrentWriter),
        Refusal::Full => Store(FreeSpaceAndRetry),
        Refusal::Busy => Store(RetryWhenAvailable),
        Refusal::IncompatibleStore => Store(UseCompatibleBuild),
        Refusal::DamagedStore => Store(RestoreIntactStore),
        Refusal::LostReply | Refusal::HostFailure => Store(ReopenStore),
        Refusal::Gap(_)
        | Refusal::WrongNumber
        | Refusal::WrongSpan
        | Refusal::WrongPage
        | Refusal::StaleTicket
        | Refusal::StatePrecondition
        | Refusal::Aborted
        | Refusal::Unposted
        | Refusal::Exhausted
        | Refusal::OversizeDemand(_)
        | Refusal::LeaseExists
        | Refusal::GenerationExhausted
        | Refusal::TooManyTickets
        | Refusal::StrictRequired => RecoveryRequired,
    }
}
