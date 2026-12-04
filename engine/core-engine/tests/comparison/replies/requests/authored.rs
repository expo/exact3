pub(super) fn authored_schedules(name: &str) -> Option<Vec<(&'static str, Vec<Input>)>> {
    use Input::{Drain, Open, Press, Reply};
    let text = Answer::Bytes(br#""answer""#);
    let fail = Answer::Failure(FailureKind::Network);
    match name {
        "web-fixture/counter/app" => Some(vec![(
            "reopen-counter",
            vec![
                Open("/counter"),
                Press("counter-increment"),
                Open("/"),
                Open("/counter"),
            ],
        )]),
        "web-fixture/layout-defaults/app" => Some(vec![(
            "rebuild-after-edit",
            vec![
                Input::Type("change", "First"),
                Open("/rebuilt"),
                Input::Type("resize", "64"),
                Open("/"),
            ],
        )]),
        "web-fixture/routes/navigate/app" => Some(vec![(
            "deep-link-and-return",
            vec![Open("/items/7"), Open("/about"), Open("/")],
        )]),
        "web-fixture/turn-shop/push-retained/app" => Some(vec![(
            "edit-and-revisit",
            vec![
                Input::Type("note-1", "kept"),
                Press("row-1"),
                Open("/other"),
                Open("/detail/1"),
                Open("/"),
            ],
        )]),
        "web-fixture/turn-startup/independent/app" => Some(vec![(
            "edit-beside-a-tab",
            vec![Press("away"), Press("change-siblings"), Press("home")],
        )]),
        "web-fixture/turn-startup/owned-visit/app" => Some(vec![(
            "choose-and-revisit",
            vec![
                Press("open-a"),
                Press("choose-a"),
                Open("/away"),
                Press("open-b"),
                Press("choose-b"),
            ],
        )]),
        // A panel shown by its route's top entry, and the rows kept under a hidden one.
        "web-fixture/turn-journey/app" => Some(vec![
            (
                "page-under-a-hidden-panel",
                vec![Press("next"), Press("cart"), Press("add"), Press("home")],
            ),
            (
                "edit-and-revisit",
                vec![
                    Press("next"),
                    Input::Type("quantity-3", "7"),
                    Open("/cart"),
                    Input::Type("draft", "note"),
                    Open("/"),
                    Press("previous"),
                ],
            ),
            ("missing-route", vec![Open("/nowhere"), Press("home")]),
        ]),
        "web-fixture/turn-startup/8/app" | "web-fixture/turn-startup/64/app" => Some(vec![
            (
                "rows-under-a-hidden-panel",
                vec![
                    Press("load-64"),
                    Press("search"),
                    Press("more"),
                    Press("home"),
                ],
            ),
            (
                "pushed-over-a-panel",
                vec![
                    Press("more"),
                    Press("open"),
                    Press("increment"),
                    Open("/cart"),
                    Press("home"),
                ],
            ),
            (
                "search-and-return",
                vec![
                    Open("/search"),
                    Input::Type("query", "a"),
                    Press("activation-0"),
                    Press("home"),
                    Press("refuse"),
                ],
            ),
        ]),
        "web-fixture/reach/app" => {
            let page = Answer::Bytes(br#"[{"id":"a","title":"first","final":false},{"id":"b","title":"last","final":true}]"#);
            Some(vec![
                ("first-page", vec![Reply(0, page)]),
                ("empty-page", vec![Reply(0, Answer::Bytes(b"[]"))]),
                ("failed-page", vec![Reply(0, fail)]),
                ("duplicate-page", vec![Reply(0, page), Reply(0, fail)]),
            ])
        }
        "web-fixture/routed-items/app" => {
            let header = Answer::Bytes(br#"{"value":"heading"}"#);
            let a = Answer::Bytes(br#"{"value":"first"}"#);
            let b = Answer::Bytes(br#"{"value":"second"}"#);
            Some(vec![
                (
                    "answer-members",
                    vec![Reply(0, header), Reply(1, a), Reply(2, b)],
                ),
                (
                    "remove-pending",
                    vec![Press("remove"), Reply(1, a), Reply(2, b), Reply(0, header)],
                ),
                (
                    "reload-members",
                    vec![
                        Reply(2, b),
                        Reply(1, a),
                        Reply(0, header),
                        Press("reload"),
                        Drain(true, fail),
                    ],
                ),
                (
                    "revisit-members",
                    vec![
                        Open("/other"),
                        Reply(2, b),
                        Open("/"),
                        Reply(1, a),
                        Reply(0, header),
                    ],
                ),
            ])
        }
        "web-fixture/feed/app" => {
            let rows = Answer::Bytes(br#"[{"id":"a","title":"A"},{"id":"b","title":"B"}]"#);
            let moved = Answer::Bytes(br#"[{"id":"b","title":"moved"},{"id":"c","title":"C"}]"#);
            Some(vec![
                (
                    "replace-rows",
                    vec![
                        Reply(0, rows),
                        Press("refresh"),
                        Reply(1, moved),
                        Press("refresh"),
                        Reply(2, fail),
                        Press("refresh"),
                        Reply(3, rows),
                    ],
                ),
                (
                    "gate-pending",
                    vec![
                        Press("toggle"),
                        Press("toggle"),
                        Reply(1, fail),
                        Press("toggle"),
                        Reply(2, rows),
                        Reply(0, moved),
                    ],
                ),
            ])
        }
        "web-fixture/sources/app" => {
            let nested = Answer::Bytes(br#"[{"number":7,"bool":true,"string":"row","optional":null,"list_option":["a"],"record_option":{"name":"kept"},"list":["b"],"record":{"name":"tag"}}]"#);
            Some(vec![
                ("nested-answer", vec![Reply(0, nested), Reply(0, fail)]),
                (
                    "field-failure",
                    vec![Reply(0, Answer::Bytes(br#"[{"number":"bad"}]"#))],
                ),
            ])
        }
        "web-fixture/saves/app" => {
            let list = Answer::Bytes(br#"[{"id":"a","title":"A"}]"#);
            let saved = Answer::Bytes(br#"{"id":"a","title":"saved"}"#);
            Some(vec![
                (
                    "queue-retry",
                    vec![
                        Reply(0, list),
                        Press("save"),
                        Press("save"),
                        Reply(1, fail),
                        Drain(false, saved),
                        Drain(false, list),
                    ],
                ),
                (
                    "assign-pending",
                    vec![
                        Press("save"),
                        Press("assign"),
                        Reply(1, saved),
                        Drain(false, list),
                    ],
                ),
            ])
        }
        "web-fixture/requests/scalar.contract" => {
            let saved = Answer::Bytes(br#"{"title":"saved"}"#);
            let loaded = Answer::Bytes(br#"[{"title":"received"}]"#);
            Some(vec![
                (
                    "failed-refresh",
                    vec![
                        Reply(0, fail),
                        Press("save"),
                        Reply(1, saved),
                        Reply(2, loaded),
                    ],
                ),
                (
                    "refresh-pending",
                    vec![
                        Press("save"),
                        Reply(1, saved),
                        Reply(0, fail),
                        Reply(2, Answer::Status),
                    ],
                ),
                (
                    "shape-retry",
                    vec![
                        Reply(0, Answer::Mistyped),
                        Press("save"),
                        Reply(1, saved),
                        Reply(2, loaded),
                    ],
                ),
            ])
        }
        "web-fixture/src3-items/app" => Some(vec![
            (
                "remove-pending",
                vec![
                    Reply(1, text),
                    Press("remove"),
                    Reply(0, fail),
                    Press("restore"),
                    Drain(false, text),
                ],
            ),
            (
                "retry",
                vec![Drain(true, fail), Press("refresh"), Drain(false, text)],
            ),
        ]),
        "web-fixture/turn-shop/back-members/app" => Some(vec![
            (
                "leave-pending",
                vec![
                    Press("home"),
                    Open("/other"),
                    Reply(0, text),
                    Open("/detail"),
                    Drain(false, text),
                ],
            ),
            (
                "answered-detail",
                vec![
                    Press("home"),
                    Drain(false, text),
                    Open("/"),
                    Open("/detail"),
                    Drain(true, fail),
                ],
            ),
        ]),
        // The panel of the second tab is made at its first selection; the one request
        // is the app's own and outlives every tab.
        "web-fixture/navigation-shell/app" => {
            let info = Answer::Bytes(br#"{"value":"fetched"}"#);
            Some(vec![
                ("ordered", vec![Press("press-first"), Reply(0, info)]),
                (
                    "second-panel",
                    vec![
                        Open("/second"),
                        Press("press-second"),
                        Reply(0, info),
                        Open("/"),
                    ],
                ),
                (
                    "late-route",
                    vec![Open("/second"), Open("/"), Reply(0, info)],
                ),
                ("failed", vec![Open("/second"), Reply(0, fail)]),
                ("never", vec![Open("/second"), Input::Observe]),
            ])
        }
        "web-fixture/requests/app" | "web-fixture/requests/branches.contract" => {
            let answer = Answer::Bytes(br#"{"data":{"answer":{"title":"received"}}}"#);
            Some(vec![
                (
                    "read-save-refresh",
                    vec![Reply(0, answer), Press("save"), Drain(false, answer)],
                ),
                (
                    "failure-retry",
                    vec![
                        Press("save"),
                        Reply(1, Answer::Failure(FailureKind::Timeout)),
                        Press("save"),
                        Drain(true, answer),
                    ],
                ),
                (
                    "replacement",
                    vec![
                        Press("save"),
                        Press("save"),
                        Reply(1, fail),
                        Drain(false, answer),
                    ],
                ),
            ])
        }
        _ => None,
    }
}
