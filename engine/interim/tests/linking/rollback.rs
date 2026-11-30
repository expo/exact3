//! A product whose plan has no list stages no document commit, so it links nothing that
//! stages one, nothing a refused one is undone from, and no copy of the whole arena
//! (LLP 1172 P9). Read from demangled symbols: drop glue counts, since holding the state
//! is what links it.

/// What only a staged commit and its undoing reach.
const STAGED: &[&str] = &[
    "begin_document_commit",
    "continue_document_commit",
    "finish_document_commit",
    "abort_document_commit",
    "restore_document",
    "snapshot_for_rollback",
    "RollbackSlot",
    "DocumentRollback",
    "StagedCommit",
    "restore_reorder_ops",
    "apply_with_held_edges",
    "apply_listed",
    "abort_staged",
];

/// A product the check reads: its binary and the plans its registry is emitted from. The
/// seed is a product with no list whose construction alone keeps a staged symbol alive.
pub struct Product {
    pub name: &'static str,
    pub plans: &'static [&'static str],
    pub seed: bool,
}

const fn product(name: &'static str, plans: &'static [&'static str]) -> Product {
    let seed = false;
    Product { name, plans, seed }
}

pub const PRODUCTS: &[Product] = &[
    product("core-host", &["apps/hello"]),
    product("notes-host", &["apps/notes"]),
    product("navigation-host", &["apps/apple-navigation"]),
    product("calls-host", &["apps/hello"]),
    Product {
        seed: true,
        ..product("kept-host", &["apps/hello"])
    },
    product("all-host", &["apps/hello", "apps/apple-list"]),
];

/// Whether the registry of a product of these plans selects the lists row, through which
/// alone a runner reaches a staged commit.
pub fn has_a_list(root: &std::path::Path, plans: &[&str]) -> bool {
    plans.iter().any(|app| {
        let plan = contract::compile_path(&root.join(app).join("app.contract")).unwrap();
        let links = exact_engine_interim::Interim::required_links(&plan.encode()).unwrap();
        links.runner.lists.is_some()
    })
}

/// One product's symbols against its registry: with no list it links nothing of a staged
/// commit, and with one it links the commit's undoing and the copy that is undone from.
pub fn check(name: &str, lists: bool, demangled: &str) -> Result<(), String> {
    let staged = linked(demangled);
    if !lists {
        return match staged.is_empty() {
            true => Ok(()),
            false => Err(format!(
                "{name} has no list and links what a staged commit needs: {staged:?}"
            )),
        };
    }
    for needed in ["abort_document_commit", "NodeArena as core"] {
        if !staged.iter().any(|line| line.contains(needed)) {
            return Err(format!("{name} has a list and links no {needed}"));
        }
    }
    Ok(())
}

/// The symbols of `demangled` that a staged commit or its undoing brought, and the copy
/// of the whole arena, whichever way the demangler spells its crates.
pub fn linked(demangled: &str) -> Vec<&str> {
    demangled
        .lines()
        .filter(|line| {
            STAGED.iter().any(|name| line.contains(name))
                || line.contains("NodeArena as core") && line.contains("Clone>::clone")
        })
        .collect()
}

#[test]
fn the_rollback_check_refuses_each_staged_symbol_and_the_arena_copy() {
    for symbol in [
        "t <exact_kernel::kernel::Kernel>::abort_document_commit",
        "t <exact_kernel::kernel::Kernel>::begin_document_commit",
        "t <exact_runner::runner::Runner<exact_engine_interim::Declared>>::restore_reorder_ops",
        "t core::ptr::drop_in_place::<exact_kernel::kernel::document::RollbackSlot>",
        "t core::ptr::drop_in_place::<alloc::boxed::Box<exact_kernel::kernel::document::DocumentRollback>>",
        "t <exact_kernel::kernel::document::StagedCommit as exact_kernel::kernel::document::Stage>::staged",
        "t <exact_kernel::arena::NodeArena as core::clone::Clone>::clone",
        "t <exact_kernel[3f2a]::arena::NodeArena as core[1c]::clone[0]::Clone>::clone",
        "t <exact_runner::runner::Runner<exact_engine_interim::Declared>>::apply_with_held_edges",
    ] {
        assert_eq!(linked(symbol), [symbol]);
    }
    // A one-phase commit, the arena's own release and another type's copy are not it.
    for symbol in [
        "t <exact_kernel::kernel::Kernel>::apply_document",
        "t core::ptr::drop_in_place::<exact_kernel::arena::NodeArena>",
        "t <exact_kernel::props::StyleProps as core::clone::Clone>::clone",
        "t <exact_runner::runner::Runner<exact_engine_interim::Declared>>::apply_once",
    ] {
        assert!(linked(symbol).is_empty(), "{symbol}");
    }
}

/// Every product with no list is held to the whole list, whatever else it selects, and
/// one symbol its construction keeps alive is refused; a product with a list must link
/// the staged commit.
#[test]
fn the_rollback_check_is_selected_by_the_registry_and_refuses_one_kept_symbol() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let kept = "t <exact_kernel::kernel::Kernel>::abort_document_commit";
    let copy = "t <exact_kernel::arena::NodeArena as core::clone::Clone>::clone";
    for product in PRODUCTS {
        let lists = has_a_list(&root, product.plans);
        assert_eq!(lists, product.name == "all-host", "{}", product.name);
        if lists {
            check(product.name, lists, "").unwrap_err();
            check(product.name, lists, kept).unwrap_err();
            check(product.name, lists, &format!("{kept}\n{copy}")).unwrap();
        } else {
            check(product.name, lists, "t main").unwrap();
            let refused = check(product.name, lists, kept).unwrap_err();
            assert!(refused.contains("abort_document_commit"), "{refused}");
        }
    }
}
