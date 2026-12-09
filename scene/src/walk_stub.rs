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

pub(crate) trait Sink {
    #[allow(dead_code)]
    const TABLES: u64;
    fn roots(&mut self, roots: Vec<u32>) -> Refusal;
    fn item(&mut self, item: Item) -> Refusal;
    fn row<R: Side>(&mut self, row: R, text: String) -> Refusal;
}
