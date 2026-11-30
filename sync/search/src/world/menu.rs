use std::borrow::Cow;

use crate::judge::Setup;
use crate::store::{Fate, FATES};
use crate::wire::{self, Request};
use exact_sync_api::{Edit, Installation, Intent, Limits};
use exact_sync_reference as reference;

/// The world's constants: the judge's setup and the menus of the app and other writers.
#[derive(Clone, Debug)]
pub struct Menu {
    pub setup: Setup,
    pub intents: Vec<(Intent, Vec<Edit>)>,
    draw: fn(&Installation, u64) -> Vec<u8>,
    pub dismiss_edit: Vec<Edit>,
    pub(crate) oversized_edit: Option<Edit>,
    pub(super) device_edit_bytes: usize,
    pub others: Vec<Vec<u8>>,
    pub(super) refused_operation: Option<(Vec<u8>, u8)>,
    busy: bool,
    /// At most this many requests, and this many replies, held by the network at once.
    pub held: usize,
    /// Whether the menu starts with the installation still to be registered.
    pub register_event: bool,
    /// Whether the network may deliver replies no server sent (`Event::Alter`).
    pub alter: bool,
    /// Check the result of `install` against LLP 1203.000 §5.7.
    pub install_table: bool,
    /// Check the installed rows, position and frontier against LLP 1203.000 §5.7 row 7.
    pub install_rows: bool,
    /// Print counts after each complete level.
    pub print_progress: bool,
    /// The observer's request: base 0, nothing acknowledged, nothing sent.
    pub observer_request: Vec<u8>,
    /// Run P9's supposition from each eligible state.
    pub progress: bool,
    /// A second store, opened from a copy of this one's image (§3.5): `Event::CopyMake` and
    /// the copy's events.
    pub copy: bool,
    /// What the copy's owner saves: an add of another title, so its actions' bytes (and the
    /// chain) differ from the first store's at the same number.
    pub copy_intent: (Intent, Vec<Edit>),
    /// A twin server that forgets no removal, driven by the same calls, to see that a *whole*
    /// reply came from a base below `floor` (coverage only).
    pub twin: bool,
    /// Whether to check opening a new store under another incarnation.
    pub new_other: bool,
}

pub const LIMITS: Limits = Limits {
    run: 2,
    kept: 4,
    rows: 2,
    gone: 2,
    pending: 2,
};

impl Menu {
    pub fn small() -> Menu {
        let installation = [0x11; 16];
        let setup = Setup {
            incarnation: 7,
            installation,
            observer: [0x22; 16],
            limits: LIMITS,
        };
        // The first draw is also a target for other writers.
        let ka = wire::note_key(&installation, 1);
        let kb = b"k".to_vec();
        let edit = vec![
            Edit {
                key: b"d".to_vec(),
                value: None,
            },
            Edit {
                key: b"d".to_vec(),
                value: Some(vec![b'1', 0, b'2']),
            },
        ];
        let intents = vec![
            (
                Intent::Add {
                    key: ka.clone(),
                    title: b"t".to_vec(),
                },
                vec![],
            ),
            (
                Intent::Add {
                    key: ka.clone(),
                    title: b"t".to_vec(),
                },
                edit,
            ),
            (
                Intent::Append {
                    key: ka.clone(),
                    text: b"x".to_vec(),
                },
                vec![],
            ),
            (Intent::Remove { key: kb.clone() }, vec![]),
            (
                Intent::Append {
                    key: vec![0xff],
                    text: b"x".to_vec(),
                },
                vec![],
            ),
            (
                Intent::Replace {
                    key: kb.clone(),
                    title: vec![b't'; 65],
                },
                vec![],
            ),
        ];
        let mut others = Vec::new();
        for k in [&ka, &kb] {
            others.push(wire::encode_op(0, k, Some(b"o")).unwrap());
            others.push(wire::encode_op(1, k, Some(b"p")).unwrap());
            others.push(wire::encode_op(2, k, None).unwrap());
            others.push(wire::encode_op(3, k, Some(b"y")).unwrap());
        }
        let observer_request = wire::encode_request(&Request {
            incarnation: setup.incarnation,
            installation: setup.observer,
            base: 0,
            acknowledged: 0,
            first: 1,
            chain: wire::chain0(&setup.observer, setup.incarnation),
            ops: vec![],
        });
        Menu {
            setup,
            intents,
            draw: wire::note_key,
            dismiss_edit: vec![
                Edit {
                    key: b"d".to_vec(),
                    value: Some(b"stale".to_vec()),
                },
                Edit {
                    key: b"d".to_vec(),
                    value: Some(b"2".to_vec()),
                },
            ],
            oversized_edit: None,
            device_edit_bytes: usize::MAX,
            others,
            refused_operation: None,
            busy: false,
            held: 2,
            register_event: false,
            alter: false,
            install_table: true,
            install_rows: true,
            print_progress: false,
            observer_request,
            progress: true,
            copy: false,
            copy_intent: (
                Intent::Add {
                    key: ka,
                    title: b"u".to_vec(),
                },
                vec![],
            ),
            twin: false,
            new_other: true,
        }
    }

    /// The installation starts unregistered and `Register` is an event (LLP 1203.000 §5.6: "until
    /// then its requests are refused as wrong peer").
    pub fn unregistered() -> Menu {
        let mut m = Menu::lean();
        m.register_event = true;
        m
    }

    /// A second store opened from a copy of this one's image, taken at any point, with the
    /// same installation; both act and exchange with the one server (§3.5).
    pub fn copied() -> Menu {
        let mut m = Menu::lean();
        m.copy = true;
        m
    }

    /// KEPT reached and GONE passed: RUN 2, KEPT 2, ROWS 2, GONE 1, PENDING 2, with three keys
    /// an app or another writer can remove (the app's first add, `k`, `c`), so that `floor`
    /// moves and a *whole* reply comes from a base below it.
    pub fn tight() -> Menu {
        let mut m = Menu::small();
        m.setup.limits = Limits {
            run: 2,
            kept: 2,
            rows: 2,
            gone: 1,
            pending: 2,
        };
        let ka = wire::note_key(&m.setup.installation, 1);
        let (kb, kc) = (b"k".to_vec(), b"c".to_vec());
        m.intents = vec![
            (
                Intent::Add {
                    key: ka.clone(),
                    title: b"t".to_vec(),
                },
                vec![],
            ),
            (Intent::Remove { key: kb.clone() }, vec![]),
        ];
        m.others = vec![
            wire::encode_op(0, &kb, Some(b"o")).unwrap(),
            wire::encode_op(0, &kc, Some(b"o")).unwrap(),
            wire::encode_op(2, &kb, None).unwrap(),
            wire::encode_op(2, &kc, None).unwrap(),
            wire::encode_op(2, &ka, None).unwrap(),
        ];
        m.twin = true;
        m
    }

    /// LLP 1203.000 §5.1's third limits: RUN 2, KEPT 6, ROWS 4, GONE 3, with PENDING `pending` (2 or
    /// 6). The lean menu's events otherwise.
    pub fn third(pending: u16) -> Menu {
        let mut m = Menu::lean();
        m.setup.limits = Limits {
            run: 2,
            kept: 6,
            rows: 4,
            gone: 3,
            pending,
        };
        if pending == 6 {
            let edit = Edit {
                key: b"d".to_vec(),
                value: Some(vec![b'x'; 16]),
            };
            m.device_edit_bytes = 16;
            m.oversized_edit = Some(edit.clone());
            m.intents.push((m.intents[0].0.clone(), vec![edit]));
        }
        m
    }

    /// The lean menu, and replies no server sent.
    pub fn altered() -> Menu {
        let mut m = Menu::lean();
        m.alter = true;
        m
    }

    /// The server refuses one operation with a reason absent from the client's Notes table.
    pub fn unknown_reason() -> Menu {
        let mut m = Menu::lean();
        let key = b"k".to_vec();
        let title = b"reserved".to_vec();
        let operation = wire::encode_op(1, &key, Some(&title)).unwrap();
        m.intents.truncate(1);
        m.intents
            .insert(0, (Intent::Replace { key, title }, vec![]));
        m.refused_operation = Some((operation, 9));
        m.others.clear();
        m.held = 1;
        m
    }

    /// The refusal menu, with a busy fate for each committing call.
    pub fn busy() -> Menu {
        let mut m = Menu::unknown_reason();
        m.busy = true;
        m
    }

    pub(super) fn commit_fates(&self) -> impl Iterator<Item = Fate> {
        FATES.into_iter().chain(self.busy.then_some(Fate::Busy))
    }

    /// Fewer intents and other writers, for deeper runs: add (with and without the edit), a
    /// rule-refused replace, and other writers' add and remove of each key. The
    /// same world, events and predicates otherwise.
    pub fn lean() -> Menu {
        let mut m = Menu::small();
        let ka = wire::note_key(&m.setup.installation, 1);
        let kb = b"k".to_vec();
        let refused = m.intents.pop().unwrap();
        m.intents.truncate(2);
        m.intents.push(refused);
        m.others = vec![
            wire::encode_op(0, &ka, Some(b"o")).unwrap(),
            wire::encode_op(2, &ka, None).unwrap(),
            wire::encode_op(0, &kb, Some(b"o")).unwrap(),
            wire::encode_op(2, &kb, None).unwrap(),
        ];
        m
    }

    /// Two adds with distinct titles and a remove, all using the same key.
    pub fn repeated_add_key() -> Menu {
        let mut m = Menu::lean();
        m.draw = |_, _| b"a1".to_vec();
        m.intents = [b"t", b"u"]
            .map(|title| {
                (
                    Intent::Add {
                        key: b"a1".to_vec(),
                        title: title.to_vec(),
                    },
                    vec![],
                )
            })
            .into();
        m.intents.push((
            Intent::Remove {
                key: b"a1".to_vec(),
            },
            vec![],
        ));
        m.others.clear();
        m.held = 1;
        m
    }

    pub(super) fn drawn_intent<'a>(&self, intent: &'a Intent, number: u64) -> Cow<'a, Intent> {
        match intent {
            Intent::Add { title, .. } => Cow::Owned(Intent::Add {
                key: (self.draw)(&self.setup.installation, number),
                title: title.clone(),
            }),
            _ => Cow::Borrowed(intent),
        }
    }

    /// Every menu, by name, for the runs of both clients.
    pub fn named(name: &str) -> Menu {
        match name {
            "small" => Menu::small(),
            "busy" => Menu::busy(),
            "lean" => Menu::lean(),
            "altered" => Menu::altered(),
            "unknown_reason" => Menu::unknown_reason(),
            "repeated_add_key" => Menu::repeated_add_key(),
            "unregistered" => Menu::unregistered(),
            "copied" => Menu::copied(),
            "tight" => Menu::tight(),
            "third" => Menu::third(2),
            "third_wide" => Menu::third(6),
            other => panic!("no menu {other}"),
        }
    }

    pub(crate) fn server_limits(&self) -> reference::Limits {
        let l = self.setup.limits;
        reference::Limits {
            run: l.run,
            kept: l.kept,
            rows: l.rows,
            gone: l.gone,
        }
    }
}
