use crate::api::Op;
use exact_engine_api::Arrival;

pub(crate) enum Between {
    Call {
        op: Op,
        edit: Option<String>,
        source: Option<SourceEdit>,
    },
    Resize(Op, Option<Arrival>),
    ResetPresentation,
}

pub(crate) enum SourceEdit {
    Declaration(exact_session_host::selection::Place),
    Argument(crate::api::EditPlace, String),
}

impl Between {
    pub(crate) fn call(&self) -> Option<&Op> {
        match self {
            Self::Call { op, .. } | Self::Resize(op, _) => Some(op),
            Self::ResetPresentation => None,
        }
    }

    pub(super) fn edit(&self) -> Option<&str> {
        match self {
            Self::Call { edit, .. } => edit.as_deref(),
            Self::Resize(..) | Self::ResetPresentation => None,
        }
    }
}
