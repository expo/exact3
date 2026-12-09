//! 200-screen first-route cold-load proof (`LLP 1209.007` D4):
//! launching a 200-screen multi-tab route table touches strictly the entry
//! screen's visit (`O(1)` vs 200 routes) rather than eagerly seating all routes.

use exact_route::{root, top, Route, Router, Table};

fn build_200_screen_table() -> Table {
    let mut routes = Vec::with_capacity(200);
    // 10 tabs, each with a tab root + 19 child screens = 200 distinct routes.
    for tab_idx in 0..10usize {
        let root_index = routes.len();
        routes.push(Route {
            name: format!("Tab{tab_idx}Root"),
            pattern: if tab_idx == 0 {
                "/".to_string()
            } else {
                format!("/tab-{tab_idx}")
            },
            parent: None,
            tab: true,
            notfound: false,
            allowed_values: None,
        });
        for child_idx in 1..20usize {
            routes.push(Route {
                name: format!("Tab{tab_idx}Screen{child_idx:02}"),
                pattern: format!("/tab-{tab_idx}/screen-{child_idx:02}"),
                parent: Some(root_index),
                tab: false,
                notfound: false,
                allowed_values: None,
            });
        }
    }
    Table { routes }
}

#[test]
fn cold_load_of_200_screen_table_seats_only_entry_route() {
    let table = build_200_screen_table();
    assert_eq!(table.routes.len(), 200);
    table.check().expect("200-screen route table is valid");

    // Rooted cold launch into screen 42 of 200 seats strictly 1 tab and 1 visit.
    let (router, refusal) = Router::launch_rooted(&table, "/tab-4/screen-07");
    assert!(refusal.is_none());
    assert_eq!(router.tabs.len(), 1);
    assert_eq!(router.tabs[0].stack.len(), 1);
    assert_eq!(top(&router).unwrap().name, "Tab4Screen07");

    // Re-rooting to another deep route stays O(1) (1 tab, 1 visit).
    let (router2, refusal2) = root(&table, router, "/tab-9/screen-19");
    assert!(refusal2.is_none());
    assert_eq!(router2.tabs.len(), 1);
    assert_eq!(router2.tabs[0].stack.len(), 1);
    assert_eq!(top(&router2).unwrap().name, "Tab9Screen19");
}

#[test]
fn seeded_unknown_route_in_200_screen_table_is_refused() {
    let table = build_200_screen_table();
    let (router, refusal) = Router::launch_rooted(&table, "/tab-99/nonexistent");
    assert!(refusal.is_some());
    assert!(router.tabs.is_empty());
}
