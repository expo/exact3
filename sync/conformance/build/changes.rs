//! Changes to LLP 1203.000 rules exercised by the blocking conformance check.

pub struct Change {
    pub name: &'static str,
    pub sentence: &'static str,
    pub allowed: bool,
    pub edits: &'static [(&'static str, &'static str)],
}

impl Change {
    pub fn apply(&self, source: &str) -> Result<String, String> {
        let mut body = source.to_owned();
        for &(old, new) in self.edits {
            let matches = body
                .as_bytes()
                .windows(old.len())
                .filter(|window| *window == old.as_bytes())
                .count();
            if matches != 1 {
                return Err(format!(
                    "{}: expected one occurrence of {old:?}, found {matches}",
                    self.name
                ));
            }
            body = body.replacen(old, new, 1);
        }
        Ok(body)
    }
}

pub const CHANGES: &[Change] = &[
    Change {
        name: "row4-removed",
        sentence: "LLP 1203.000 §5.5 row 4: first number − 1 above frontier: response: gap",
        allowed: false,
        edits: &[
            (r#"        if req.first - 1 > frontier {
            return self.bare_response(1, &req);
        }
"#, ""),
        ],
    },
    Change {
        name: "rows5-6-swapped",
        sentence: "LLP 1203.000 §5.5 The first row that holds decides the reply (row 5 before row 6)",
        allowed: false,
        edits: &[
            (r#"        // Row 5: first number - 1 below the stored acknowledged: stale.
        if req.first - 1 < acknowledged {
            return self.bare_response(4, &req);
        }
"#, ""),
            (r#"        let end = computed.last().copied().unwrap_or(start);
        if end != req.chain {
            return self.bare_response(2, &req);
        }
"#, r#"        let end = computed.last().copied().unwrap_or(start);
        if end != req.chain {
            return self.bare_response(2, &req);
        }
        if req.first - 1 < acknowledged {
            return self.bare_response(4, &req);
        }
"#),
        ],
    },
    Change {
        name: "cmp-row3-ack-ge-first",
        sentence: "LLP 1203.000 §5.5 row 3: the request's acknowledged ... above first number − 1",
        allowed: false,
        edits: &[
            (r#"            || req.acknowledged > req.first - 1
"#, r#"            || req.acknowledged >= req.first - 1
"#),
        ],
    },
    Change {
        name: "limit-row8-kept-is-run",
        sentence: "LLP 1203.000 §5.5 row 8: more than KEPT above",
        allowed: false,
        edits: &[
            ("u128::from(greater) + u128::from(self.limits.kept)", "u128::from(greater) + u128::from(self.limits.run)"),
        ],
    },
    Change {
        name: "kept-verdict-above-ack-dropped",
        sentence: "LLP 1203.000 §5.5 Deciding: the verdicts at or below it ... are dropped (one early)",
        allowed: false,
        edits: &[
            ("            inst.verdicts.retain(|&n, _| n > greater);", "            inst.verdicts.retain(|&n, _| n > greater + 1);"),
        ],
    },
    Change {
        name: "floor-moved-on-add-of-removed",
        sentence: "LLP 1203.000 §5.4 An add of a removed key forgets its removal and leaves floor as it was",
        allowed: false,
        edits: &[
            (r#"                self.gone.remove(&key);
                self.rows.insert(key, (row, position));"#, r#"                if let Some(p) = self.gone.remove(&key) {
                    self.floor = self.floor.max(p);
                }
                self.rows.insert(key, (row, position));"#),
        ],
    },
    Change {
        name: "resp-base-is-position",
        sentence: "LLP 1203.000 §5.2 Every response repeats the request's ... base",
        allowed: false,
        edits: &[
            (r#"        out.extend_from_slice(&base.to_be_bytes());
        out.extend_from_slice(&self.position.to_be_bytes());"#, r#"        let _ = base;
        out.extend_from_slice(&self.position.to_be_bytes());
        out.extend_from_slice(&self.position.to_be_bytes());"#),
        ],
    },
    Change {
        name: "add-title-check-removed",
        sentence: "LLP 1203.000 §5.3 add: title over 64 bytes: refused, title too long (1)",
        allowed: false,
        edits: &[
            (r#"            Operation::Add { key, title } => {
                if title.len() > 64 {
                    Judged::Refused(1)
                } else if"#, r#"            Operation::Add { key, title } => {
                if"#),
        ],
    },
    Change {
        name: "position-twice-per-decision",
        sentence: "LLP 1203.000 §5.9 How far apart are positions? One apart: an event each",
        allowed: false,
        edits: &[
            (r#"            let Some(position) = self.position.checked_add(1) else {
                break;
            };"#, r#"            let Some(position) = self.position.checked_add(2) else {
                break;
            };"#),
        ],
    },
    Change {
        name: "register-again-resets",
        sentence: "LLP 1203.000 §5.6 Registering one already registered changes nothing",
        allowed: false,
        edits: &[
            (r#"        if self.installations.contains_key(&installation) {
            return;
        }
"#, ""),
        ],
    },
    Change {
        name: "start-position-one-below",
        sentence: "LLP 1203.000 §5.4 position: where the server started (0, or a suite's choice, LLP 1203.000 §5.6) and the count of events since",
        allowed: false,
        edits: &[
            (r#"            limits,
            position,
            rows: BTreeMap::new(),"#, r#"            limits,
            position: position.saturating_sub(1),
            rows: BTreeMap::new(),"#),
        ],
    },
    Change {
        name: "cmp-row7-ge-max",
        sentence: "LLP 1203.000 §5.5 row 7: position plus the count of numbers above frontier passes 2^64 − 1",
        allowed: false,
        edits: &[
            ("        if u128::from(self.position) + u128::from(new_count) > u128::from(u64::MAX) {", "        if u128::from(self.position) + u128::from(new_count) >= u128::from(u64::MAX) {"),
        ],
    },
    Change {
        name: "other-last-answers-0",
        sentence: "LLP 1203.000 §5.6 At position 2^64 − 1 ... one that would change a row is not made: the door returns 2 with reason 5",
        allowed: false,
        edits: &[
            ("                None => vec![2, 5],", "                None => vec![0],"),
        ],
    },
    Change {
        name: "stop-leading-part-kept",
        sentence: "LLP 1203.000 §5.5 Deciding, as one change that a stop leaves whole or absent (a leading part of the run decided and kept)",
        allowed: false,
        edits: &[
            (r#"            let _ = self.request(bytes);
        }
        self.restart();
    }

    /// Another writer's change stopped inside"#, r#"            // The run cut to its first operation, chained from the kept value.
            let cut = read_request(bytes, self.limits.run).and_then(|req| {
                let inst = self.installations.get(&req.installation)?;
                let start = *inst.chains.get(&(req.first - 1))?;
                let op = *req.operations.first()?;
                let mut b = bytes[..49].to_vec();
                b.extend_from_slice(&chain_next(&start, op));
                b.extend_from_slice(&1u16.to_be_bytes());
                b.extend_from_slice(&(op.len() as u16).to_be_bytes());
                b.extend_from_slice(op);
                Some(b)
            });
            let _ = self.request(cut.as_deref().unwrap_or(bytes));
        }
        self.restart();
    }

    /// Another writer's change stopped inside"#),
        ],
    },
    Change {
        name: "stop-other-row-without-position",
        sentence: "LLP 1203.000 §5.6 Changed: position grows by one and the row or removal takes it (stopped: the row without its position)",
        allowed: false,
        edits: &[
            (r#"            let _ = self.other(operation);
        }
        self.restart();
    }
}"#, r#"            if let Judged::Changed(change) = self.judge(operation) {
                let at = self.position;
                self.commit(change, at);
            }
        }
        self.restart();
    }
}"#),
        ],
    },
    Change {
        name: "stop-restart-forgets-verdicts",
        sentence: "LLP 1203.000 §5.6 A call stopped inside ... followed by a restart; Restart. Nothing in LLP 1203.000 §5.4 is lost (the kept verdicts lost)",
        allowed: false,
        edits: &[
            (r#"            let _ = self.request(bytes);
        }
        self.restart();
    }

    /// Another writer's change stopped inside"#, r#"            let _ = self.request(bytes);
            for inst in self.installations.values_mut() {
                inst.verdicts.clear();
            }
        }
        self.restart();
    }

    /// Another writer's change stopped inside"#),
        ],
    },
    Change {
        name: "eight-installations",
        sentence: "LLP 1203.000 §5.6 Register an installation (a ninth registration is ignored)",
        allowed: false,
        edits: &[
            ("if self.installations.contains_key(&installation)", "if self.installations.len() == 8 || self.installations.contains_key(&installation)"),
        ],
    },
    Change {
        name: "truncate-key-at-nul",
        sentence: "LLP 1203.000 §5.2 Text is compared by its bytes (key cut at a zero byte)",
        allowed: false,
        edits: &[
            (r#"    let (key, rest) = read_text(rest, 1, 128)?;
    match tag {"#, r#"    let (key, rest) = read_text(rest, 1, 128)?;
    let key = key.split('\0').next().unwrap().to_owned();
    match tag {"#),
        ],
    },
    Change {
        name: "byte-sized-gone-count",
        sentence: "LLP 1203.000 §5.4 The GONE newest removals are kept (the removal count saturates at 255)",
        allowed: false,
        edits: &[
            ("while self.gone.len() >", "while usize::from(u8::try_from(self.gone.len()).unwrap_or(u8::MAX)) >"),
        ],
    },
    Change {
        name: "title-counted-in-characters",
        sentence: "LLP 1203.000 §5.3 An add's title is at most 64 bytes (characters are counted)",
        allowed: false,
        edits: &[
            (r#"            Operation::Add { key, title } => {
                if title.len() > 64 {"#, r#"            Operation::Add { key, title } => {
                if title.chars().count() > 64 {"#),
        ],
    },
    Change {
        name: "body-counted-in-characters",
        sentence: "LLP 1203.000 §5.3 An append leaves a body of at most 256 bytes (characters are counted)",
        allowed: false,
        edits: &[
            ("} else if row.body.len() + text.len() > 256 {", "} else if row.body.chars().count() + text.chars().count() > 256 {"),
        ],
    },
    Change {
        name: "control-stop-made-when-even",
        sentence: "LLP 1203.000 §5.6 Which of the two is the server's to say (control: whole when the number is even)",
        allowed: true,
        edits: &[
            (r#"    pub fn stopped_request(&mut self, bytes: &[u8], choice: u64) {
        if choice % 2 == 1 {"#, r#"    pub fn stopped_request(&mut self, bytes: &[u8], choice: u64) {
        if choice % 2 == 0 {"#),
        ],
    },
];
