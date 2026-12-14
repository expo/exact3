use crate::dynamic;
use exact_core_plan::{tabs, Links, SourceLinks, StyleColumn, FULL_THEME, IMAGES, SOURCES, TABS};
use exact_plan::Plan;

pub(super) const DATA: SourceLinks = SOURCES
    .with_members()
    .with_pages()
    .with_viewport()
    .with_host_facts()
    .with_page();

/// Use the same links for preview admission and session startup (LLP 1258.003).
pub fn development(plan: &Plan, column: StyleColumn, accounts: bool) -> Links {
    static ACCOUNT_SOURCES: SourceLinks = DATA.with_accounts();
    let base = dynamic(column);
    Links {
        data: if accounts {
            Some(&ACCOUNT_SOURCES)
        } else {
            base.data
        },
        theme: Some(FULL_THEME),
        property_mask: (base.property_mask & !TABS) | tabs(plan) | IMAGES,
        ..base
    }
}
