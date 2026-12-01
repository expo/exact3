use super::*;

impl Candidates {
    pub(crate) fn retain_listed<R: SourceKind>(&self, attempt: &mut Attempt<R>, maps: &[MapRow]) {
        for p in &self.pairs {
            let owner = [p.pair.low, p.pair.high][p.source].to_entity();
            let r = attempt
                .revisions
                .iter_mut()
                .find(|r| r.kept.binding.collider == owner)
                .unwrap();
            for &(a, b) in &p.keys {
                let key = self.logical(boundary::key(p.pair, a as u32, b as u32));
                if !maps.iter().any(|row| row.0 == key) {
                    let (_, patch) = self.patch(key).unwrap();
                    attempt.dirty |= r.kept.slots.contact(key, patch, &r.names, &[], p.source);
                }
            }
        }
    }
}
