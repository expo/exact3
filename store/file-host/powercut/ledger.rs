use exact_store_api::{Batch, Durability, Operation};
use std::{collections::BTreeMap, fmt};

pub(crate) type Rows = BTreeMap<Vec<u8>, Vec<u8>>;

pub(crate) struct Edit {
    pub key: u32,
    pub value: Option<(usize, u64)>,
}

impl Edit {
    fn bytes(&self) -> Option<Vec<u8>> {
        self.value
            .map(|(len, word)| word.to_le_bytes().into_iter().cycle().take(len).collect())
    }
}

impl fmt::Display for Edit {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.value {
            Some((len, word)) => write!(out, "{}:{len}:{word}", self.key),
            None => write!(out, "{}:-", self.key),
        }
    }
}

pub(crate) fn batch(edits: &[Edit]) -> Batch {
    Batch::new(edits.iter().map(|edit| {
        let key = edit.key.to_be_bytes().to_vec();
        match edit.bytes() {
            Some(value) => Operation::Put(key, value),
            None => Operation::Delete(key),
        }
    }))
    .expect("bounded generated batch")
}

enum Action {
    Open(u64),
    Commit(Durability, Vec<Edit>),
    Destroy,
}

impl Action {
    fn lost(&self) -> &'static str {
        match self {
            Self::Open(_) => "epoch-regressed",
            Self::Commit(..) => "lost-strict",
            Self::Destroy => "lost-destroy",
        }
    }
}

pub(crate) struct Ledger {
    actions: Vec<Action>,
    promised: usize,
    strict: usize,
    destroyed: usize,
    epoch: u64,
}

impl Ledger {
    #[cfg(all(feature = "powercut-native", not(feature = "powercut-sqlite")))]
    pub(crate) fn before_first_creation(&self) -> bool {
        self.promised == 0 && self.actions.iter().all(|a| matches!(a, Action::Open(_)))
    }

    pub(crate) fn parse(lines: &str) -> Option<Self> {
        let mut actions = Vec::new();
        let mut promised = 0;
        let mut strict = 0;
        let mut destroyed = 0;
        let mut pending = None;
        let mut number = 0;
        let mut highest_open = 0;
        let mut epoch = 0;
        for line in lines.lines() {
            let fields: Vec<_> = line.split_ascii_whitespace().collect();
            match fields.as_slice() {
                ["O", value] if pending.is_none() => {
                    let value = value.parse().ok()?;
                    if value <= highest_open {
                        return None;
                    }
                    highest_open = value;
                    actions.push(Action::Open(value));
                    pending = Some(("o", value));
                }
                ["D"] if pending.is_none() && epoch != 0 => {
                    actions.push(Action::Destroy);
                    pending = Some(("d", 0));
                }
                ["S", seq, class, content] if pending.is_none() && epoch != 0 => {
                    number += 1;
                    if seq.parse::<u64>().ok()? != number {
                        return None;
                    }
                    let durability = match *class {
                        "S" => Durability::Strict,
                        "R" => Durability::Relaxed,
                        _ => return None,
                    };
                    let edits = content.split(',').map(parse_edit).collect::<Option<_>>()?;
                    actions.push(Action::Commit(durability, edits));
                    pending = Some(("A", number));
                }
                ["o", value] if pending == Some(("o", value.parse().ok()?)) => {
                    epoch = highest_open;
                    promised = actions.len();
                    pending = None;
                }
                ["d"] if pending == Some(("d", 0)) => {
                    epoch = 0;
                    strict = 0;
                    promised = actions.len();
                    destroyed = promised;
                    pending = None;
                }
                ["A", seq] if pending == Some(("A", seq.parse().ok()?)) => {
                    if matches!(actions.last()?, Action::Commit(Durability::Strict, _)) {
                        promised = actions.len();
                        strict = promised;
                    }
                    pending = None;
                }
                _ => return None,
            }
        }
        Some(Self {
            actions,
            promised,
            strict,
            destroyed,
            epoch,
        })
    }

    #[cfg(any(not(feature = "powercut-sqlite"), test))]
    pub(crate) fn verify(&self, rows: &Rows, epoch: u64, last: u64) -> Vec<&'static str> {
        self.verify_matching(rows, epoch, Some(last), PartialEq::eq)
    }

    #[cfg(feature = "powercut-sqlite")]
    pub(crate) fn verify_rows(&self, rows: &Rows, epoch: u64) -> Vec<&'static str> {
        self.verify_matching(rows, epoch, None, PartialEq::eq)
    }

    fn verify_matching(
        &self,
        rows: &Rows,
        epoch: u64,
        last: Option<u64>,
        equal: impl Fn(&Rows, &Rows) -> bool,
    ) -> Vec<&'static str> {
        let mut expected = Rows::new();
        let mut current_epoch = 0;
        let mut commit = 0;
        let mut matched = None;
        for (prefix, next) in self.actions.iter().map(Some).chain([None]).enumerate() {
            if current_epoch == epoch
                && last.is_none_or(|last| commit == last)
                && equal(&expected, rows)
            {
                if prefix >= self.promised {
                    return Vec::new();
                }
                matched = Some(prefix);
            }
            match next {
                Some(Action::Open(value)) => current_epoch = *value,
                Some(Action::Destroy) => {
                    expected.clear();
                    current_epoch = 0;
                    commit = 0;
                }
                Some(Action::Commit(_, edits)) => {
                    commit += 1;
                    for edit in edits {
                        let key = edit.key.to_be_bytes().to_vec();
                        if let Some(value) = edit.bytes() {
                            expected.insert(key, value);
                        } else {
                            expected.remove(&key);
                        }
                    }
                }
                None => {}
            }
        }
        let mut findings = Vec::new();
        if epoch < self.epoch {
            findings.push("epoch-regressed");
        }
        if let Some(prefix) = matched {
            if prefix < self.destroyed {
                findings.push("lost-destroy");
            }
            if prefix < self.strict && prefix >= self.destroyed {
                findings.push("lost-strict");
            }
            if findings.is_empty() {
                findings.push(self.actions[self.promised - 1].lost());
            }
        } else {
            findings.push("not-a-prefix");
        }
        findings
    }
}

fn parse_edit(text: &str) -> Option<Edit> {
    let (key, value) = text.split_once(':')?;
    let key = key.parse().ok()?;
    let value = if value == "-" {
        None
    } else {
        let (len, word) = value.split_once(':')?;
        let len = len.parse().ok()?;
        if len > 8192 {
            return None;
        }
        Some((len, word.parse().ok()?))
    };
    Some(Edit { key, value })
}

#[cfg(test)]

mod tests {
    use super::*;

    fn verify(ledger: &str, rows: &Rows, epoch: u64, commit: u64) -> Result<(), &'static str> {
        match Ledger::parse(ledger)
            .expect("valid test ledger")
            .verify(rows, epoch, commit)
            .first()
        {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }

    const TRACE: &str = concat!(
        "O 1\no 1\n",
        "S 1 R 2:1:2,3:1:3\nA 1\n",
        "S 2 S 2:-,4:1:4\nA 2\n",
        "S 3 R 5:1:5\n",
    );

    fn rows(keys: &[u32]) -> Rows {
        keys.iter()
            .map(|&key| (key.to_be_bytes().to_vec(), vec![key as u8]))
            .collect()
    }

    #[test]
    fn exact_prefix_includes_the_relaxed_batch_before_strict() {
        assert_eq!(verify(TRACE, &rows(&[3, 4]), 1, 2), Ok(()));
        assert_eq!(verify(TRACE, &rows(&[3, 4, 5]), 1, 3), Ok(()));
        assert_eq!(verify(TRACE, &rows(&[2, 3]), 1, 1), Err("lost-strict"));
        assert_eq!(verify(TRACE, &rows(&[4]), 1, 2), Err("not-a-prefix"));
        assert_eq!(verify(TRACE, &rows(&[2, 3, 4]), 1, 2), Err("not-a-prefix"));
    }

    #[test]
    fn acknowledged_epoch_and_destroy_have_a_commit_point() {
        let reopened = format!("{}A 3\nO 2\no 2\n", TRACE);
        assert_eq!(verify(&reopened, &rows(&[3, 4, 5]), 2, 3), Ok(()));
        assert_eq!(
            verify(&reopened, &rows(&[3, 4, 5]), 1, 3),
            Err("epoch-regressed")
        );
        let destroying = format!("{reopened}D\n");
        assert_eq!(verify(&destroying, &Rows::new(), 0, 0), Ok(()));
        assert_eq!(verify(&destroying, &rows(&[3, 4, 5]), 2, 3), Ok(()));
        let destroyed = format!("{destroying}d\n");
        assert_eq!(
            verify(&destroyed, &rows(&[3, 4, 5]), 2, 3),
            Err("lost-destroy")
        );
        let recreated = format!("{destroyed}O 3\no 3\nS 4 S 6:1:6\nA 4\n");
        assert_eq!(verify(&recreated, &rows(&[6]), 3, 1), Ok(()));
        assert_eq!(
            verify(&recreated, &Rows::new(), 0, 0),
            Err("epoch-regressed")
        );
    }

    #[test]
    fn refuses_seeded_half_batch() {
        let half = rows(&[3]);
        let ledger = Ledger::parse("O 1\no 1\nS 1 S 2:1:2,3:1:3\nA 1\n").unwrap();
        assert_eq!(ledger.verify(&half, 1, 1), ["not-a-prefix"]);
        assert!(ledger.verify(&rows(&[2, 3]), 1, 1).is_empty());
        let seed = |expected: &Rows, recovered: &Rows| {
            recovered
                .iter()
                .all(|(key, value)| expected.get(key) == Some(value))
        };
        assert!(
            ledger.verify_matching(&half, 1, Some(1), seed).is_empty(),
            "the negative control must reproduce a checker that accepts half"
        );
    }

    #[test]
    #[ignore = "fails by design, run by the power-cut seed command"]
    fn seeded_checker_accepts_half() {
        let ledger = Ledger::parse("O 1\no 1\nS 1 S 2:1:2,3:1:3\nA 1\n").unwrap();
        let accepts_half = |expected: &Rows, recovered: &Rows| {
            recovered
                .iter()
                .all(|(key, value)| expected.get(key) == Some(value))
        };
        assert_eq!(
            ledger.verify_matching(&rows(&[3]), 1, Some(1), accepts_half),
            ["not-a-prefix"],
            "half-batch seed escaped the prefix checker"
        );
    }
}
