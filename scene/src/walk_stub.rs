use crate::*;

#[derive(Default)]
pub struct Facts<'a> {
    pub(crate) work: Option<&'a core::cell::Cell<[usize; 3]>>,
}

impl Facts<'_> {
    pub(crate) fn count_input(&self) {
        if let Some(work) = self.work {
            let mut counts = work.get();
            counts[2] += 1;
            work.set(counts);
        }
    }
}

impl Role {
    /// Parse an authored ARIA `role` attribute token list against `scene/tables/scene.json`.
    pub fn authored(value: &str) -> Refused<Option<Role>> {
        if value.trim().is_empty() {
            return Ok(None);
        }
        let named = |token: &str| {
            let alias = ROLE_ALIASES.iter().find(|(a, _)| a.eq_ignore_ascii_case(token));
            Role::named(token).or(alias.map(|(_, r)| *r))
        };
        match value.split_ascii_whitespace().find_map(named) {
            Some(role) => Ok(Some(role)),
            None => Err(format!("role `{value}` is not in scene/tables/scene.json; add it there")),
        }
    }
}

pub(crate) trait Sink {
    #[allow(dead_code)]
    const TABLES: u64;
    fn roots(&mut self, roots: Vec<u32>) -> Refusal;
    fn item(&mut self, item: Item) -> Refusal;
    fn row<R: Side>(&mut self, row: R, text: String) -> Refusal;
}
