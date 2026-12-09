//! Sources declared in Contract (LLP 1162.001): the runner writes the
//! request from the plan's row and the call's arguments, the host runs it as
//! it runs any source's, and the runner reads the reply into the shape. No
//! data module is asked.

pub use exact_data_seam::fetches::{
    declared_request, decode_reply_of, decode_source_reply, request_of,
};

use super::*;
use crate::request::{Answer, Outcome};
use exact_plan::TypesId;

impl<D: DataSource> Runner<D> {
    /// Whether `source` can be asked now: the data module's once it is
    /// ready, a declared source always, since no module answers it.
    pub(super) fn source_ready(&self, source: &str) -> bool {
        self.data.ready() || self.plan.fetch_named(source).is_some()
    }

    /// The request declared source `source` makes for `args` (D1): a
    /// resource's is a read, a send's a write (D4).
    pub(super) fn fetch_answer(
        &mut self,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        if D::answers_accounts() {
            return self.account_fetch_answer(source, args);
        }

        (self.request_parts().declared)(&self.plan, source, args, &|secret| {
            self.store.read(secret).ok()?.map(|v| v.to_string())
        })
        .map(Answer::Later)
    }

    /// The reply to declared source `source`'s request, read into `ty` (D2),
    /// or the failure a TypeScript source's would be (D5).
    pub(super) fn fetch_parse(
        &mut self,
        ty: TypesId,
        source: &str,
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        (self.request_parts().decode)(&self.plan, ty, source, outcome).map(Answer::Now)
    }

    /// [`Self::fetch_answer`] for the account link's source, which gives each declared
    /// header's credential (LLP 1172.009 E5).
    fn account_fetch_answer(&mut self, source: &str, args: &[Value]) -> Result<Answer, DataError> {
        let declared = self.request_parts().declared;
        declared(&self.plan, source, args, &|secret| {
            self.data.header_secret(&self.store, secret)
        })
        .map(Answer::Later)
    }
}
