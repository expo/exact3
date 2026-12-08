//! The body every product shares: boot the plan named on the command line with the
//! product's generated links, run each action that takes no parameter, type into
//! the field named `a`, and print the published texts.
use exact_plan::{ActionsId, EventKind, Value};

macro_rules! product {
    ($links:expr $(,)?) => {
        $crate::run::product!($links, |_| {})
    };
    ($links:expr, $settle:expr $(,)?) => {{
        const LINKS: exact_core_plan::Links = $links;
        $crate::run::run_with::<{ LINKS.data.is_some() }, { LINKS.selection() }>(LINKS, $settle);
    }};
}
pub(crate) use product;

pub fn run_with<const DATA: bool, const SELECT: u32>(
    links: exact_core_plan::Links,
    settle: impl FnOnce(&mut exact_core_plan::Session<DATA, SELECT>),
) {
    let path = std::env::args_os()
        .nth(1)
        .expect("supply the compiled plan");
    let p = std::rc::Rc::new((links.decode.decode)(&std::fs::read(path).unwrap()).unwrap());
    let mut session = exact_core_plan::boot_linked::<DATA, SELECT>(
        &p,
        1,
        Default::default(),
        "/",
        0.,
        links.in_column(exact_core_plan::StyleColumn::Web),
    )
    .unwrap();
    settle(&mut session);
    for (i, action) in p.actions.iter().enumerate() {
        if action.params.len == 0 {
            session.action(ActionsId(i as u32), &[]).unwrap();
        }
    }
    if let Some(field) = session.target("a") {
        session
            .dispatch(field, EventKind::Input, Some(Value::str("typed")))
            .unwrap();
    }
    let reader = session.reader();
    let mut at = 0;
    while let Some(node) = reader.node_at(at) {
        println!("{at}: {:?}", node.text);
        at += 1;
    }
    if let Some(mut retire) = session.take_layout_retirement() {
        while !retire() {
            std::thread::yield_now();
        }
    }
}
