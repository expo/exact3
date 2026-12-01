//! What of an app's structure a host projects into its platform's bars
//! (LLP 1115.001 D11; `kernel/src/bars.rs`): the header-shaped route, read
//! from the kernel's tree and from a host's own mirror of it as words, what
//! a route shows of the bar, and a navigation root's tabs.

use exact_kernel::bars::{self, fact, Bar, HeaderShape};
use exact_kernel::{Kernel, NodeType, Op, PropId, PropValue, StyleId, StyleProps, StyleValue};

/// A tree written as (id, type, props, children), applied whole.
struct Node(u32, NodeType, &'static [(PropId, &'static str)], Vec<Node>);

fn ops(node: &Node, out: &mut Vec<Op>) {
    out.push(Op::CreateView {
        id: node.0,
        node_type: node.1,
    });
    for (prop, value) in node.2 {
        let value = match (*prop, value.parse::<i64>()) {
            (PropId::AccessibilityHeadingLevel, Ok(level)) => PropValue::Int(level),
            (PropId::Disabled, _) => PropValue::Bool(*value == "true"),
            _ => PropValue::Str((*value).into()),
        };
        out.push(Op::SetProp {
            id: node.0,
            prop: *prop,
            value,
        });
    }
    for child in &node.3 {
        ops(child, out);
    }
    out.push(Op::SetChildren {
        id: node.0,
        children: node.3.iter().map(|c| c.0).collect(),
    });
}

fn kernel(root: Node) -> Kernel {
    let mut kernel = Kernel::with_monospace();
    let mut out = Vec::new();
    ops(&root, &mut out);
    out.push(Op::AttachRoot { id: root.0 });
    kernel.apply(0, 1, &out).unwrap();
    kernel
}

const HEADER: &[(PropId, &str)] = &[(PropId::SemanticTag, "header")];
const H1: &[(PropId, &str)] = &[
    (PropId::AccessibilityRole, "heading"),
    (PropId::AccessibilityHeadingLevel, "1"),
];
const HEADING: &[(PropId, &str)] = &[(PropId::AccessibilityRole, "heading")];
const BACK: &[(PropId, &str)] = &[(PropId::Id, "back")];
const SEARCH: &[(PropId, &str)] = &[(PropId::Type, "search")];
const TABLIST: &[(PropId, &str)] = &[(PropId::AccessibilityRole, "tablist")];

fn view(id: u32, children: Vec<Node>) -> Node {
    Node(id, NodeType::View, &[], children)
}
fn button(id: u32, props: &'static [(PropId, &'static str)]) -> Node {
    Node(id, NodeType::Pressable, props, vec![])
}
fn text(id: u32, props: &'static [(PropId, &'static str)]) -> Node {
    Node(id, NodeType::Text, props, vec![])
}

/// Shelf's library: a level-1 heading, a button after it, a search field.
/// Its add form: the Back control, a heading, a button.
fn shelf() -> Kernel {
    kernel(view(
        1,
        vec![
            view(
                10,
                vec![
                    Node(
                        11,
                        NodeType::View,
                        HEADER,
                        vec![
                            text(12, H1),
                            button(13, &[]),
                            Node(14, NodeType::TextInput, SEARCH, vec![]),
                        ],
                    ),
                    view(15, vec![]),
                ],
            ),
            view(
                20,
                vec![Node(
                    21,
                    NodeType::View,
                    HEADER,
                    vec![button(22, BACK), text(23, HEADING), button(24, &[])],
                )],
            ),
        ],
    ))
}

fn pressed(id: u32) -> bool {
    matches!(id, 13 | 22 | 24 | 32 | 41 | 42)
}

#[test]
fn a_header_is_a_bar_with_its_heading_its_buttons_and_its_search_field() {
    let kernel = shelf();
    let shape = kernel
        .header_shape(10, Some("back"), false, &pressed)
        .unwrap();
    assert_eq!(
        shape,
        HeaderShape {
            header: 11,
            heading: Some(12),
            level: 1,
            leading: vec![],
            trailing: vec![13],
            items: vec![13],
            search: Some(14),
            segments: None,
            tap: None,
        }
    );
}

#[test]
fn the_back_control_is_the_platforms_own_back_on_a_pushed_route_and_an_item_elsewhere() {
    let kernel = shelf();
    // Pushed: the platform's Back stands for it, and it is no item.
    let pushed = kernel
        .header_shape(20, Some("back"), true, &pressed)
        .unwrap();
    assert_eq!(
        (pushed.leading, pushed.trailing, pushed.items),
        (vec![], vec![24], vec![22, 24])
    );
    assert_eq!(pushed.level, 2, "a heading that says no level is ARIA's 2");
    // The root of a presented stack has no such Back: a leading item.
    let presented = kernel
        .header_shape(20, Some("back"), false, &pressed)
        .unwrap();
    assert_eq!(
        (presented.leading, presented.trailing),
        (vec![22], vec![24])
    );
    // No root names a Back control: every button is an item.
    let unnamed = kernel.header_shape(20, None, true, &pressed).unwrap();
    assert_eq!(unnamed.leading, vec![22]);
}

#[test]
fn what_is_not_header_shaped_is_no_bar() {
    // No header first; a header with no heading that holds a text; one with
    // two; a level with no heading role (LLP 1115.000 D12.5); a text in a
    // button is no title.
    let level: &[(PropId, &str)] = &[(PropId::AccessibilityHeadingLevel, "1")];
    for (name, route) in [
        (
            "the header is not first",
            view(
                10,
                vec![
                    view(15, vec![]),
                    Node(11, NodeType::View, HEADER, vec![text(12, H1)]),
                ],
            ),
        ),
        (
            "no heading, and a text the bar has no place for",
            view(
                10,
                vec![Node(
                    11,
                    NodeType::View,
                    HEADER,
                    vec![button(13, &[]), view(17, vec![text(16, &[])])],
                )],
            ),
        ),
        (
            "no heading and nothing to place",
            view(
                10,
                vec![Node(11, NodeType::View, HEADER, vec![view(17, vec![])])],
            ),
        ),
        (
            "two headings",
            view(
                10,
                vec![Node(
                    11,
                    NodeType::View,
                    HEADER,
                    vec![text(12, H1), text(16, HEADING)],
                )],
            ),
        ),
        (
            "a level alone",
            view(
                10,
                vec![Node(
                    11,
                    NodeType::View,
                    HEADER,
                    vec![text(12, level), button(13, &[])],
                )],
            ),
        ),
        (
            "a first child that is no header",
            view(10, vec![view(11, vec![text(12, H1)])]),
        ),
    ] {
        let kernel = kernel(view(1, vec![route]));
        assert_eq!(
            kernel.header_shape(10, None, true, &pressed),
            None,
            "{name}"
        );
    }
}

/// A header that holds only what the bar places (buttons, a
/// readout, boxes around or between them) is the bar with no title, its
/// items trailing as SwiftUI's automatic placement puts them, and the
/// stack's Back control leading.
#[test]
fn a_header_of_buttons_alone_is_a_bar_with_no_title() {
    let kernel = kernel(view(
        10,
        vec![
            Node(
                11,
                NodeType::View,
                HEADER,
                vec![
                    button(22, BACK),
                    view(17, vec![]),
                    view(
                        18,
                        vec![button(13, &[]), Node(70, NodeType::Text, STATUS, vec![])],
                    ),
                ],
            ),
            view(15, vec![]),
        ],
    ));
    let presented = kernel
        .header_shape(10, Some("back"), false, &pressed)
        .unwrap();
    assert_eq!(
        presented,
        HeaderShape {
            header: 11,
            heading: None,
            level: 0,
            leading: vec![22],
            trailing: vec![13, 70],
            items: vec![22, 13],
            search: None,
            segments: None,
            tap: None,
        }
    );
    let pushed = kernel
        .header_shape(10, Some("back"), true, &pressed)
        .unwrap();
    assert_eq!((pushed.leading, pushed.trailing), (vec![], vec![13, 70]));
    // A host's mirror: route > header > [button, box > [button]], the boxes
    // said; no heading (0), level 0, two trailing items.
    let words = [
        0,
        1,
        fact::HEADER | fact::BOX,
        2,
        fact::PRESS,
        0,
        fact::BOX,
        1,
        fact::PRESS,
        0,
    ];
    assert_eq!(
        bars::header_shape_words(&words, 0),
        Some(vec![1, 0, 0, 0, 0, 0, 0, 2, 2, 2, 4, 2, 4])
    );
    // A mirror that does not say a box is one: what it holds may show.
    let unsaid = [
        0,
        1,
        fact::HEADER | fact::BOX,
        2,
        fact::PRESS,
        0,
        0,
        1,
        fact::PRESS,
        0,
    ];
    assert_eq!(bars::header_shape_words(&unsaid, 0), None);
}

/// The bar has one place for a search field and one for a tablist: a header
/// with no heading and two of either keeps them in the page, as the compiler
/// warns, rather than losing the second.
#[test]
fn a_header_with_no_heading_and_two_search_fields_or_tablists_is_no_bar() {
    let one = |extra: Vec<Node>| {
        let mut children = vec![
            button(13, &[]),
            Node(14, NodeType::TextInput, SEARCH, vec![]),
        ];
        children.extend(extra);
        kernel(view(
            10,
            vec![Node(11, NodeType::View, HEADER, children), view(15, vec![])],
        ))
    };
    assert!(
        one(vec![])
            .header_shape(10, None, false, &pressed)
            .is_some(),
        "one field: the bar holds it"
    );
    let two_fields = one(vec![Node(16, NodeType::TextInput, SEARCH, vec![])]);
    assert_eq!(two_fields.header_shape(10, None, false, &pressed), None);
    let two_tablists = one(vec![
        Node(30, NodeType::View, TABLIST, vec![button(32, &[])]),
        Node(31, NodeType::View, TABLIST, vec![button(33, &[])]),
    ]);
    assert_eq!(two_tablists.header_shape(10, None, false, &pressed), None);
}

#[test]
fn a_pressable_around_the_heading_is_the_title_and_a_tablist_its_segments() {
    let kernel = kernel(view(
        10,
        vec![
            Node(
                11,
                NodeType::View,
                HEADER,
                vec![
                    button(41, &[]),
                    // Pressable, and it holds the heading: the title's group.
                    Node(
                        42,
                        NodeType::Pressable,
                        &[],
                        vec![view(43, vec![text(12, HEADING)]), text(44, &[])],
                    ),
                    Node(30, NodeType::View, TABLIST, vec![button(32, &[])]),
                    // A button that opens a menu is an item with no `press`.
                    button(50, &[(PropId::Popovertarget, "more")]),
                    // One that only hides a popover is not.
                    button(
                        51,
                        &[
                            (PropId::Popovertarget, "more"),
                            (PropId::Popovertargetaction, "hide"),
                        ],
                    ),
                ],
            ),
            Node(60, NodeType::View, MORE, vec![]),
        ],
    ));
    let shape = kernel.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!(shape.tap, Some(42));
    assert_eq!(shape.heading, Some(12));
    assert_eq!(shape.segments, Some(30));
    assert_eq!(shape.leading, vec![41]);
    assert_eq!(
        shape.trailing,
        vec![50],
        "the tabs are segments, never items"
    );
    assert_eq!(shape.items, vec![41, 50]);
}

const MORE: &[(PropId, &str)] = &[(PropId::Id, "more"), (PropId::Popover, "auto")];
const CLEAR: &[(PropId, &str)] = &[(PropId::Id, "clear"), (PropId::SemanticTag, "dialog")];
const STATUS: &[(PropId, &str)] = &[(PropId::AccessibilityRole, "status")];

/// A readout (`role="status"`, LLP 1075.003 §9.15) is an item on its side of
/// the heading, in order among the buttons, and no button: nothing presses
/// it, and what it holds (a dot, a text) is its face, never the subtitle's.
#[test]
fn a_readout_is_an_item_that_is_no_button() {
    let header = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![
                Node(70, NodeType::Text, STATUS, vec![]),
                button(41, &[]),
                text(12, HEADING),
                button(42, &[]),
                Node(
                    71,
                    NodeType::View,
                    STATUS,
                    vec![view(72, vec![]), text(73, &[])],
                ),
            ],
        )],
    ));
    let shape = header.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!(shape.leading, vec![70, 41]);
    assert_eq!(shape.trailing, vec![42, 71], "after the button, as written");
    assert_eq!(shape.items, vec![41, 42], "nothing presses a readout");
    // A status around the heading is no readout: its heading is the title.
    let around = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![Node(71, NodeType::View, STATUS, vec![text(12, HEADING)])],
        )],
    ));
    let shape = around.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!(shape.heading, Some(12));
    assert!(shape.trailing.is_empty() && shape.leading.is_empty());
    // A host's mirror: route > header > [heading, button, status > text].
    let words = [
        0,
        1,
        fact::HEADER,
        3,
        fact::HEADING,
        0,
        fact::PRESS,
        0,
        fact::STATUS,
        1,
        0,
        0,
    ];
    // Two trailing items, the button and the readout; one button.
    assert_eq!(
        bars::header_shape_words(&words, 0),
        Some(vec![1, 3, 2, 0, 0, 0, 0, 2, 1, 3, 4, 3])
    );
}

type Props = &'static [(PropId, &'static str)];

/// Whether a header button with no `press` is an item is whether what it
/// invokes, as HTML resolves it (`exact_kernel::Invocation`), opens what it
/// names: a popover, or a dialog shown modally (an alert's button that
/// says `commandfor` alone was left out of the iOS bar).
#[test]
fn a_header_button_is_an_item_when_its_invocation_opens_what_it_names() {
    let cases: &[(Props, bool, &str)] = &[
        (
            &[
                (PropId::Commandfor, "more"),
                (PropId::Command, "toggle-popover"),
            ],
            true,
            "a command-only toggle",
        ),
        (
            &[
                (PropId::Popovertarget, "more"),
                (PropId::Popovertargetaction, "HIDE"),
            ],
            false,
            "a hide, in any case",
        ),
        (
            &[(PropId::Popovertarget, "nothing")],
            false,
            "a target that names nothing",
        ),
        (&[(PropId::Popovertarget, "")], false, "an empty target"),
        (
            &[
                (PropId::Popovertarget, "more"),
                (PropId::Commandfor, "more"),
                (PropId::Command, "hide-popover"),
            ],
            false,
            "a commandfor governs its popovertarget",
        ),
        (
            &[
                (PropId::Commandfor, "clear"),
                (PropId::Command, "show-modal"),
            ],
            true,
            "a command that shows a dialog modally",
        ),
        (
            &[(PropId::Commandfor, "clear"), (PropId::Command, "close")],
            false,
            "a command that only closes the dialog",
        ),
        (
            &[
                (PropId::Commandfor, "more"),
                (PropId::Command, "show-modal"),
            ],
            false,
            "show-modal on a popover that is no dialog",
        ),
    ];
    for (props, menu, why) in cases {
        let kernel = kernel(view(
            10,
            vec![
                Node(
                    11,
                    NodeType::View,
                    HEADER,
                    vec![text(12, H1), button(50, props)],
                ),
                Node(60, NodeType::View, MORE, vec![]),
                Node(61, NodeType::View, CLEAR, vec![]),
            ],
        ));
        let items = kernel
            .header_shape(10, None, true, &pressed)
            .map(|s| s.items);
        assert_eq!(
            items.is_some_and(|items| items.contains(&50)),
            *menu,
            "{why}"
        );
    }
}

#[test]
fn a_menu_written_inside_the_header_is_its_buttons_menu_not_more_items() {
    // header > [heading, button opening "more", menu "more" > [row, row]]:
    // a sort menu, whose rows must not become bar buttons.
    const OPENS: Props = &[(PropId::Popovertarget, "more")];
    const MENU: Props = &[
        (PropId::Id, "more"),
        (PropId::Popover, "auto"),
        (PropId::AccessibilityRole, "menu"),
    ];
    let tree = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![
                text(12, H1),
                button(50, OPENS),
                Node(
                    60,
                    NodeType::View,
                    MENU,
                    vec![button(41, &[]), button(42, &[])],
                ),
            ],
        )],
    ));
    let shape = tree.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!(shape.items, vec![50]);
    assert_eq!(shape.trailing, vec![50]);
    // A dialog written there is the top layer's too.
    const DIALOG: Props = &[(PropId::SemanticTag, "dialog")];
    let tree = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![
                text(12, H1),
                Node(60, NodeType::View, DIALOG, vec![button(41, &[])]),
            ],
        )],
    ));
    let shape = tree.header_shape(10, None, true, &pressed).unwrap();
    assert!(shape.items.is_empty(), "{:?}", shape.items);
}

#[test]
fn a_header_button_wrapping_a_popover_with_a_heading_is_an_item_not_the_titles_tap() {
    // header > [heading "Library", button press=sort > popover > heading
    // "Order"]: the popover's heading is the top layer's, so the button is
    // a bar item, not the pressable around the title.
    const POPOVER: Props = &[(PropId::Popover, "auto")];
    let tree = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![
                text(12, H1),
                Node(
                    41,
                    NodeType::Pressable,
                    &[],
                    vec![Node(60, NodeType::View, POPOVER, vec![text(61, HEADING)])],
                ),
            ],
        )],
    ));
    let shape = tree.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!(shape.heading, Some(12));
    assert_eq!(shape.tap, None);
    assert_eq!(shape.items, vec![41]);
    assert_eq!(shape.trailing, vec![41]);
    // A dialog wrapped the same way is the top layer's too.
    const DIALOG: Props = &[(PropId::SemanticTag, "dialog")];
    let tree = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![
                text(12, H1),
                Node(
                    41,
                    NodeType::Pressable,
                    &[],
                    vec![Node(60, NodeType::View, DIALOG, vec![text(61, HEADING)])],
                ),
            ],
        )],
    ));
    let shape = tree.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!((shape.tap, shape.items), (None, vec![41]));
}

/// A disabled button is UIKit's disabled bar item, shown dimmed, whether or
/// not anything would press it (a "● Clock" label as one); a button
/// that presses nothing and is not disabled is still no item.
#[test]
fn a_disabled_header_button_is_an_item_though_nothing_presses_it() {
    const NATIVE: Props = &[
        (PropId::Type, "button"),
        (PropId::AccessibilityRole, "button"),
    ];
    const DISABLED: Props = &[
        (PropId::Type, "button"),
        (PropId::AccessibilityRole, "button"),
        (PropId::Disabled, "true"),
    ];
    const BARE: Props = &[
        (PropId::AccessibilityRole, "button"),
        (PropId::Disabled, "true"),
    ];
    const ENABLED: Props = &[
        (PropId::Type, "button"),
        (PropId::AccessibilityRole, "button"),
        (PropId::Disabled, "false"),
    ];
    let tree = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![
                text(12, H1),
                Node(51, NodeType::Control, DISABLED, vec![]),
                Node(52, NodeType::Control, NATIVE, vec![]),
                Node(53, NodeType::Pressable, BARE, vec![]),
                Node(54, NodeType::Control, ENABLED, vec![]),
            ],
        )],
    ));
    let shape = tree.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!((shape.items, shape.trailing), (vec![51, 53], vec![51, 53]));
    // One around the heading is no item and no tap: the heading in it is the title.
    let tree = kernel(view(
        10,
        vec![Node(
            11,
            NodeType::View,
            HEADER,
            vec![Node(51, NodeType::Control, DISABLED, vec![text(12, H1)])],
        )],
    ));
    let shape = tree.header_shape(10, None, true, &pressed).unwrap();
    assert_eq!(
        (shape.heading, shape.tap, shape.items),
        (Some(12), None, vec![])
    );
}

#[test]
fn a_route_that_says_no_bar_or_hides_its_header_has_none() {
    let mut kernel = shelf();
    assert!(kernel.header_shape(10, None, false, &pressed).is_some());
    let none = PropValue::Str("none".into());
    kernel
        .apply(
            0,
            2,
            &[Op::SetProp {
                id: 10,
                prop: PropId::NavigationBar,
                value: none,
            }],
        )
        .unwrap();
    assert_eq!(kernel.header_shape(10, None, false, &pressed), None);
    let mut hidden = StyleProps::default();
    hidden
        .set_dynamic(StyleId::Display, &StyleValue::Text("none".into()))
        .unwrap();
    kernel
        .apply(
            0,
            3,
            &[Op::SetStyle {
                id: 21,
                patch: Box::new(hidden),
            }],
        )
        .unwrap();
    assert_eq!(
        kernel.header_shape(20, None, false, &pressed),
        None,
        "a header the web does not show is no bar's"
    );
}

/// A header whose author wrote `appearance: none` keeps its authored bar on
/// every host (LLP 1075.003 §9.10); one the compiler only implied it
/// for is still the bar's.
#[test]
fn a_header_that_writes_appearance_none_is_no_bar() {
    let mut kernel = shelf();
    let id = 11; // route 10's header
    let mut implied = StyleProps::default();
    implied
        .set_dynamic(StyleId::Appearance, &StyleValue::Text("none".into()))
        .unwrap();
    let mut written = implied.clone();
    written.written = written.mask;
    kernel
        .apply(
            0,
            2,
            &[Op::SetStyle {
                id,
                patch: Box::new(implied),
            }],
        )
        .unwrap();
    assert!(
        kernel.header_shape(10, None, false, &pressed).is_some(),
        "implied is not written"
    );
    kernel
        .apply(
            0,
            3,
            &[Op::SetStyle {
                id,
                patch: Box::new(written),
            }],
        )
        .unwrap();
    assert_eq!(kernel.header_shape(10, None, false, &pressed), None);
}

/// The same route as a host's mirror hands it: the route, then its first
/// child's subtree in preorder, two words a node.
#[test]
fn a_hosts_own_mirror_of_the_tree_reads_the_same_rule() {
    let h1 = fact::HEADING | 1 << fact::LEVEL;
    // route > header > [back button, heading, button, search]
    let words = [
        0,
        1,
        fact::HEADER,
        4,
        fact::PRESS | fact::BACK,
        0,
        h1,
        0,
        fact::PRESS,
        1,
        0,
        0,
        fact::SEARCH,
        0,
    ];
    // header 1, heading 3 (+1), level 1, no tap, search 6 (+1), no tablist;
    // one leading, one trailing, two items.
    assert_eq!(
        bars::header_shape_words(&words, 0),
        Some(vec![1, 4, 1, 0, 7, 0, 1, 1, 2, 2, 4, 2, 4])
    );
    // Pushed: the Back control is the platform's, in neither list.
    assert_eq!(
        bars::header_shape_words(&words, bars::BACK_IS_PLATFORMS),
        Some(vec![1, 4, 1, 0, 7, 0, 0, 1, 2, 4, 2, 4])
    );
    // The projection: a hidden header, or a route that says no bar, has none,
    // and the shape alone is still read.
    let mut hidden = words;
    hidden[2] |= fact::HIDDEN;
    assert_eq!(bars::header_shape_words(&hidden, bars::PROJECTED), None);
    assert!(bars::header_shape_words(&hidden, 0).is_some());
    let mut authored = words;
    authored[2] |= fact::AUTHORED;
    assert_eq!(bars::header_shape_words(&authored, bars::PROJECTED), None);
    assert!(bars::header_shape_words(&authored, 0).is_some());
    // A header that is a popover or a dialog is the top layer's, never the bar.
    let mut layer = words;
    layer[2] |= fact::LAYER;
    assert_eq!(bars::header_shape_words(&layer, bars::PROJECTED), None);
    assert!(bars::header_shape_words(&layer, 0).is_some());
    let mut refused = words;
    refused[0] |= fact::NO_BAR;
    assert_eq!(bars::header_shape_words(&refused, bars::PROJECTED), None);
    assert!(bars::header_shape_words(&words, bars::PROJECTED).is_some());
    // Words that are not one tree answer nothing.
    assert_eq!(bars::header_shape_words(&[], 0), None);
    assert_eq!(bars::header_shape_words(&[0, 1], 0), None, "a child owed");
    assert_eq!(
        bars::header_shape_words(&[0, 0, 0, 0], 0),
        None,
        "two roots"
    );
    assert_eq!(bars::header_shape_words(&[0], 0), None);
}

/// A child the web does not show (`display: none`), or one inside a box
/// that is, is no item and no heading: the bar is the header's without it.
#[test]
fn a_headers_hidden_children_are_left_out_of_the_rule() {
    let h1 = fact::HEADING | 1 << fact::LEVEL;
    // route > header > [back button, heading, hidden button]
    let button = [
        0,
        1,
        fact::HEADER,
        3,
        fact::PRESS | fact::BACK,
        0,
        h1,
        0,
        fact::PRESS | fact::HIDDEN,
        0,
    ];
    // One leading item and one button: Back.
    assert_eq!(
        bars::header_shape_words(&button, 0),
        Some(vec![1, 4, 1, 0, 0, 0, 1, 0, 1, 2, 2])
    );
    // route > header > [heading, hidden box > [button, heading]]
    let boxed = [
        0,
        1,
        fact::HEADER,
        2,
        h1,
        0,
        fact::HIDDEN,
        2,
        fact::PRESS,
        0,
        fact::HEADING,
        0,
    ];
    assert_eq!(
        bars::header_shape_words(&boxed, 0),
        Some(vec![1, 3, 1, 0, 0, 0, 0, 0, 0])
    );
    // route > header > [heading, hidden heading]: one heading shown.
    let headings = [
        0,
        1,
        fact::HEADER,
        2,
        h1,
        0,
        fact::HEADING | fact::HIDDEN,
        0,
    ];
    assert_eq!(
        bars::header_shape_words(&headings, 0),
        Some(vec![1, 3, 1, 0, 0, 0, 0, 0, 0])
    );
    // A pressable around a hidden heading is an item, not the title's tap.
    // route > header > [heading, button > hidden heading]
    let tap = [
        0,
        1,
        fact::HEADER,
        2,
        h1,
        0,
        fact::PRESS,
        1,
        fact::HEADING | fact::HIDDEN,
        0,
    ];
    assert_eq!(
        bars::header_shape_words(&tap, 0),
        Some(vec![1, 3, 1, 0, 0, 0, 0, 1, 1, 3, 3])
    );
}

#[test]
fn what_a_route_shows_of_the_bar() {
    assert_eq!(
        Bar::of(true, true, true, true),
        Bar::Hidden,
        "the author says none"
    );
    assert_eq!(Bar::of(false, true, false, true), Bar::Header);
    assert_eq!(Bar::of(false, false, true, true), Bar::Back);
    assert_eq!(
        Bar::of(false, false, true, false),
        Bar::Hidden,
        "a platform whose Back is not a bar's button"
    );
    assert_eq!(Bar::of(false, false, false, true), Bar::Hidden);
}

#[test]
fn a_roots_tabs_are_the_panels_its_own_tablist_names() {
    let tab = |id: u32, controls: &'static [(PropId, &'static str)]| {
        Node(id, NodeType::Pressable, controls, vec![])
    };
    const A: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tab"),
        (PropId::AccessibilityControls, "panel-a"),
    ];
    const B: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tab"),
        (PropId::AccessibilityControls, "panel-b"),
    ];
    const NOWHERE: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tab"),
        (PropId::AccessibilityControls, "panel-z"),
    ];
    const PANEL_A: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tabpanel"),
        (PropId::Id, "panel-a"),
    ];
    const PANEL_B: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tabpanel"),
        (PropId::Id, "panel-b"),
    ];
    const ROUTE: &[(PropId, &str)] = &[(PropId::NavigationKey, "1")];
    let kernel = kernel(view(
        1,
        vec![
            view(
                2,
                vec![
                    Node(
                        3,
                        NodeType::View,
                        PANEL_A,
                        // A route's own tablist (a segmented filter) is the route's.
                        vec![Node(
                            5,
                            NodeType::View,
                            ROUTE,
                            vec![Node(6, NodeType::View, TABLIST, vec![tab(7, B)])],
                        )],
                    ),
                    Node(4, NodeType::View, PANEL_B, vec![]),
                ],
            ),
            // The tabs in the order written; one names no panel.
            Node(
                8,
                NodeType::View,
                TABLIST,
                vec![tab(9, B), tab(10, NOWHERE), tab(11, A)],
            ),
        ],
    ));
    let tabs = kernel.root_tabs(1).unwrap();
    assert_eq!(tabs.tablist, 8);
    assert_eq!(tabs.tabs, vec![9, 11]);
    assert_eq!(tabs.panels, vec![4, 3]);
    // A root with no tablist of its own is one stack.
    assert_eq!(kernel.root_tabs(5), None);
    assert_eq!(kernel.root_tabs(99), None);
}

/// LLP 1141.002 D1: the first root tab whose `rel` holds the token
/// `search`, ASCII case-insensitively, is the app's search tab, known
/// before its panel holds anything; a `rel` without the token is not.
#[test]
fn a_root_tab_with_rel_search_is_the_search_tab() {
    let tab = |id: u32, props: &'static [(PropId, &'static str)]| {
        Node(id, NodeType::Pressable, props, vec![])
    };
    const TABLIST: &[(PropId, &str)] = &[(PropId::AccessibilityRole, "tablist")];
    const PLAIN: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tab"),
        (PropId::AccessibilityControls, "panel-a"),
        (PropId::Rel, "nofollow"),
    ];
    const SEARCH: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tab"),
        (PropId::AccessibilityControls, "panel-b"),
        (PropId::Rel, "help  SEARCH"),
    ];
    const SECOND: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tab"),
        (PropId::AccessibilityControls, "panel-c"),
        (PropId::Rel, "search"),
    ];
    let panel =
        |id: u32, name: &'static [(PropId, &'static str)]| Node(id, NodeType::View, name, vec![]);
    const PANEL_A: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tabpanel"),
        (PropId::Id, "panel-a"),
    ];
    const PANEL_B: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tabpanel"),
        (PropId::Id, "panel-b"),
    ];
    const PANEL_C: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tabpanel"),
        (PropId::Id, "panel-c"),
    ];
    let kernel = kernel(view(
        1,
        vec![
            panel(2, PANEL_A),
            panel(3, PANEL_B),
            panel(4, PANEL_C),
            Node(
                5,
                NodeType::View,
                TABLIST,
                vec![tab(6, PLAIN), tab(7, SEARCH), tab(8, SECOND)],
            ),
        ],
    ));
    let tabs = kernel.root_tabs(1).unwrap();
    assert_eq!(tabs.tabs, vec![6, 7, 8]);
    assert_eq!(
        tabs.search,
        Some(1),
        "the first tab whose rel holds `search`"
    );
    assert!(bars::rel_has("noopener Search", "search"));
    assert!(!bars::rel_has("searching", "search"));
}

#[test]
fn a_linked_panel_inside_the_tablist_belongs_to_the_root() {
    const LIST: &[(PropId, &str)] = &[(PropId::AccessibilityRole, "tablist")];
    const TAB: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tab"),
        (PropId::AccessibilityControls, "panel"),
    ];
    const PANEL: &[(PropId, &str)] = &[
        (PropId::AccessibilityRole, "tabpanel"),
        (PropId::Id, "panel"),
    ];
    let kernel = kernel(view(
        1,
        vec![Node(
            2,
            NodeType::View,
            LIST,
            vec![
                Node(3, NodeType::Pressable, TAB, vec![]),
                Node(4, NodeType::View, PANEL, vec![view(5, vec![])]),
            ],
        )],
    ));
    let tabs = kernel.root_tabs(1).unwrap();
    assert_eq!(tabs.tablist, 2);
    assert_eq!(tabs.tabs, [3]);
    assert_eq!(tabs.panels, [4]);
}

/// A native host skips its scan for modal targets on a page with no popover and no node
/// tagged `dialog`: the kernel counts those nodes as they are tagged, retagged, cleared and
/// destroyed, and a refused batch changes the count no more than the tree.
#[cfg(exact_native)]
#[test]
fn the_kernel_counts_the_nodes_tagged_dialog() {
    let mut k = Kernel::with_monospace();
    let tag = |id, value: &str| Op::SetProp {
        id,
        prop: PropId::SemanticTag,
        value: PropValue::from(value),
    };
    let view = |id| Op::CreateView {
        id,
        node_type: NodeType::View,
    };
    k.apply(
        0,
        1,
        &[
            view(1),
            view(2),
            view(3),
            Op::SetChildren {
                id: 1,
                children: vec![2, 3],
            },
            Op::AttachRoot { id: 1 },
        ],
    )
    .unwrap();
    assert!(!k.has_dialog_tag());
    k.apply(0, 2, &[tag(2, "dialog"), tag(3, "dialog")])
        .unwrap();
    assert!(k.has_dialog_tag());
    k.apply(0, 3, &[tag(2, "section"), tag(3, "dialog")])
        .unwrap();
    assert!(k.has_dialog_tag());
    k.apply(
        0,
        4,
        &[Op::ClearProp {
            id: 3,
            prop: PropId::SemanticTag,
        }],
    )
    .unwrap();
    assert!(!k.has_dialog_tag());
    assert!(k.apply(0, 5, &[tag(2, "dialog"), tag(99, "x")]).is_err());
    assert!(!k.has_dialog_tag());
    k.apply(0, 6, &[tag(2, "dialog")]).unwrap();
    assert!(k.has_dialog_tag());
    k.apply(
        0,
        7,
        &[Op::SetChildren {
            id: 1,
            children: vec![3],
        }],
    )
    .unwrap();
    k.apply(0, 8, &[Op::DestroyView { id: 2 }]).unwrap();
    assert!(!k.has_dialog_tag());
}
