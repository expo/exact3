use super::*;

#[derive(Clone, Copy)]
enum Fault {
    SplitCommit,
    StaticHead,
    LastWrite,
    CompareSequenceOnly,
    SkipAbsentRemove,
    DropUncertainFence,
    /// A set of the title staged as a put of the row: it upserts an absent key.
    SetUpserts,
}

struct Mutated<'a> {
    port: OriginInterim<'a>,
    fault: Fault,
}

impl OriginPort for Mutated<'_> {
    fn open(&mut self, app_id: &str, name: &str) -> Result<OriginHead, OriginRefusal> {
        self.port.open(app_id, name)
    }

    fn head(&self) -> Result<OriginHead, OriginRefusal> {
        self.port.head().map(|head| match self.fault {
            Fault::StaticHead => OriginHead::default(),
            _ => head,
        })
    }

    fn edit(&mut self, mut input: Edit) -> EditDelivery {
        if let Ok(head) = self.port.head() {
            if matches!(self.fault, Fault::CompareSequenceOnly)
                && input.expected_head.seq == head.seq
            {
                input.expected_head = head;
            }
            if matches!(self.fault, Fault::SkipAbsentRemove)
                && input.writes == [Write::Remove(key("never-present"))]
            {
                return committed(input.op, head);
            }
        }
        if matches!(self.fault, Fault::SetUpserts) {
            for write in &mut input.writes {
                if let Write::Set { key, fields } = write {
                    if let ([Value::Text(id)], [(9, Value::Text(title))]) = (&key[..], &fields[..])
                    {
                        *write = Write::Put(row(id, title));
                    }
                }
            }
        }
        let delivery = self.port.edit(input.clone());
        match (&delivery, self.fault) {
            (
                EditDelivery::Answer(EditReply::Refused {
                    why: OriginRefusal::KeyPresent { index },
                    ..
                }),
                Fault::SplitCommit,
            ) if *index > 0 => {
                input.writes.truncate(*index);
                assert!(matches!(
                    self.port.edit(input),
                    EditDelivery::Answer(EditReply::Committed { .. })
                ));
            }
            (
                EditDelivery::Answer(EditReply::Refused {
                    why: OriginRefusal::InvalidWrite { index, .. },
                    ..
                }),
                Fault::LastWrite,
            ) if *index > 0 && *index + 1 == input.writes.len() => {
                input.writes.pop();
                assert!(matches!(
                    self.port.edit(input),
                    EditDelivery::Answer(EditReply::Committed { .. })
                ));
            }
            (EditDelivery::Reconcile { .. }, Fault::DropUncertainFence) => {
                self.port.open(APP, NAME).unwrap();
            }
            _ => {}
        }
        delivery
    }

    fn read(&self, from: &Cut, reverse: bool, limit: usize) -> Result<OriginWindow, OriginRefusal> {
        self.port.read(from, reverse, limit)
    }
}

#[test]
fn seeded_origin_admission_accepts_a_source_binding() {
    let error = check_admission(|catalog, app, name| {
        let mutated = Descriptor {
            sources: &[],
            collections: catalog.collections,
        };
        OriginInterim::admit(&mutated, app, name).map(drop)
    })
    .unwrap_err();
    assert_eq!(error, "admitted an origin with a source binding");
    println!("{error}");
}

#[test]
fn seeded_origin_edit_faults_are_refused() {
    use Fault::*;
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let cases = [
        (
            SplitCommit,
            vec![
                Write::Put(row("new", "body")),
                Write::Add(row("new", "duplicate")),
            ],
            "ordered run after Answer(Refused",
        ),
        (
            LastWrite,
            vec![Write::Put(row("new", "body")), Write::Remove(vec![])],
            "ordered run after Answer(Refused",
        ),
        (StaticHead, vec![Write::Put(row("new", "body"))], "head"),
        (
            SkipAbsentRemove,
            vec![Write::Remove(key("never-present"))],
            "reply",
        ),
    ];
    for (fault, writes, expected) in cases {
        let mut model = Model::default();
        let input = edit(1, model.head, writes);
        let mut port = Mutated {
            port: OriginInterim::admit(&catalog, APP, NAME).unwrap(),
            fault,
        };
        port.open(APP, NAME).unwrap();
        let error = compare_step(&mut port, &mut model, input).unwrap_err();
        assert!(error.starts_with(expected), "{error}");
        println!("{error}");
    }

    let error = compare(Mutated {
        port: OriginInterim::admit(&catalog, APP, NAME).unwrap(),
        fault: CompareSequenceOnly,
    })
    .unwrap_err();
    assert!(error.ends_with("damage fence"), "{error}");
    println!("{error}");
}

#[test]
fn seeded_origin_uncertainty_leaves_the_wrong_branch_or_drops_the_fence() {
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let mut port = OriginInterim::admit(&catalog, APP, NAME).unwrap();
    port.uncertain_next(Uncertain::Unapplied);
    let error = edges::check_uncertain(&mut port, Uncertain::Applied).unwrap_err();
    assert_eq!(error, "uncertain recovery head");
    println!("{error}");

    let mut port = Mutated {
        port: OriginInterim::admit(&catalog, APP, NAME).unwrap(),
        fault: Fault::DropUncertainFence,
    };
    port.port.uncertain_next(Uncertain::Applied);
    let error = edges::check_uncertain(&mut port, Uncertain::Applied).unwrap_err();
    assert_eq!(error, "uncertain fence");
    println!("{error}");
}

#[test]
fn seeded_origin_set_that_upserts_is_refused_by_the_generated_cases() {
    let catalog = Descriptor {
        sources: &[],
        collections: &[collection(ID)],
    };
    let error = compare(Mutated {
        port: OriginInterim::admit(&catalog, APP, NAME).unwrap(),
        fault: Fault::SetUpserts,
    })
    .unwrap_err();
    assert!(error.contains("KeyMissing"), "{error}");
    println!("{error}");
}
