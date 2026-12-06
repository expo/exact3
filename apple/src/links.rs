#[cfg(exact_apple_canvas)]
use crate::canvas::InputSource as RegistrySource;
#[cfg(not(exact_apple_canvas))]
use exact_engine_interim::Declared as RegistrySource;
use exact_engine_interim::{
    Answering, Linked, Links, ListFeedbackEntry, ReplyEntry, SeekDriver, SelectedLinks,
    SelectedRequests, LISTS_WITHOUT_SEEK, RECEIPTS, ROW_PAIRS, WALK,
};
use std::ffi::c_void;
#[cfg(not(exact_core_product))]
include!("../link_table.rs");
/// Each archive constructs and consumes a registry for one engine source.
#[repr(C)]
pub struct Registry<S: Answering = RegistrySource> {
    pub linked: Linked,
    pub open_at_creation: bool,
    reply: Option<ReplyEntry<S>>,
    seek: Option<SeekDriver<S>>,
    lists: Option<ListFeedbackEntry<S>>,
}

pub type FixedRegistry = Registry;

impl<S: Answering> Registry<S> {
    pub fn new(linked: Linked) -> Self {
        Self {
            linked,
            open_at_creation: true,
            reply: None,
            seek: None,
            lists: None,
        }
    }

    pub fn core() -> Self {
        Self::new(Linked(Links::CORE, WALK))
    }

    pub fn into_raw(self) -> *mut c_void {
        Box::into_raw(Box::new(self)).cast()
    }

    /// # Safety
    /// The pointer owns a live registry for this archive's source and transfers once.
    pub unsafe fn take(raw: *mut c_void) -> Self {
        *Box::from_raw(raw.cast())
    }

    pub fn selected(mut self) -> SelectedLinks<S> {
        self.keep_selected_entries();
        SelectedLinks::from_registry(self.linked, self.reply, self.seek, self.lists)
    }

    fn keep_selected_entries(&mut self) {
        if self.reply.is_some() && self.linked.0.requests.is_none() {
            self.reply = None;
        }
        if self.seek.is_some() && !self.linked.0.lists.is_some_and(|lists| lists.has_seek()) {
            self.seek = None;
        }
    }

    /// The requests row: requests without account classification, which a
    /// product links only through the account row below.
    pub fn select_requests(&mut self) {
        self.linked.0.requests = Some(SelectedRequests::ORDINARY);
        self.reply = Some(ReplyEntry::LINKED);
    }

    /// The account requests row, for a plan that needs account classification.
    pub fn select_account_requests(&mut self) {
        self.select_requests();
        self.linked.0.requests = Some(SelectedRequests::ACCOUNT);
    }

    pub fn select_lists(&mut self) {
        self.linked.0.lists = Some(&LISTS_WITHOUT_SEEK);
        self.linked.1 = ROW_PAIRS;
        self.lists = Some(SelectedLinks::<S>::LIST_FEEDBACK);
    }

    pub fn select_seek(&mut self) {
        self.select_lists();
        self.linked.0.lists = SELECTED.lists;
        self.seek = Some(SelectedLinks::<S>::SEEK);
    }
}

/// The core links, publishing by walking.
///
/// A product on the incremental core has no registry, so its archive exports no row of one:
/// an exported row would compile the current engine into the archive.
///
/// # Safety
/// Transfer the returned link selection once to exact_session_create.
#[cfg(not(exact_core_product))]
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_links_create() -> *mut c_void {
    FixedRegistry::core().into_raw()
}

/// # Safety
/// Transfer the returned registry once to the session constructor and open its URL.
#[cfg(not(exact_core_product))]
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_links_create_deferred() -> *mut c_void {
    let mut links = FixedRegistry::core();
    links.open_at_creation = false;
    links.into_raw()
}
/// What each optional link selects: the runner's, except the router, which is the engine's
/// checked router (a URL the location table refuses is a refused turn).
const SELECTED: Links = Links {
    router: Some(exact_engine_interim::checked_router),
    ..Links::ALL
};
// The registry has no row for the publisher yet, so each optional link selects receipts with
// it; a plan that changes its screen with the core alone publishes by walking until it does.
#[cfg(not(exact_core_product))]
macro_rules! exports {
    (@one request requests => requests) => {
        #[cfg(test)]
        pub mod requests {
            use super::*;
            pub unsafe fn select(raw: *mut c_void) {
                (*raw.cast::<FixedRegistry>()).select_requests();
            }
        }
    };
    (@one request requests_account => requests) => {
        #[cfg(test)]
        pub mod requests_account {
            use super::*;
            pub unsafe fn select(raw: *mut c_void) {
                (*raw.cast::<FixedRegistry>()).select_account_requests();
            }
        }
    };
    (@one request $name:ident => $field:ident) => {
        #[cfg(test)]
        pub mod $name {
            use super::*;
            pub unsafe fn select(raw: *mut c_void) {
                let selection = &mut *raw.cast::<Linked>();
                selection.0.$field = SELECTED.$field;
            }
        }
    };
    (@one core lists => lists) => { exports!(@list lists select_lists); };
    (@one core list_seek => lists) => { exports!(@list list_seek select_seek); };
    // A list row installs typed entries, so each archive exports its own for its source.
    (@list $name:ident $select:ident) => {
        pub mod $name {
            use super::*;
            /// # Safety
            /// Selection belongs to the fixed archive and is live and exclusive.
            #[cfg_attr(
                any(not(feature = "captured-archive"), exact_apple_canvas),
                export_name = concat!("exact_links_", stringify!($name))
            )]
            pub unsafe extern "C" fn select(raw: *mut c_void) {
                (*raw.cast::<FixedRegistry>()).$select();
            }
        }
    };
    (@one core $name:ident => $field:ident) => {
        pub mod $name {
            use super::*;
            /// # Safety
            /// Selection is live and exclusive, before transfer to create.
            #[export_name = concat!("exact_links_", stringify!($name))]
            pub unsafe extern "C" fn select(raw: *mut c_void) {
                // Every archive registry has Linked as its first field.
                let selection = &mut *raw.cast::<Linked>();
                (selection.0.$field, selection.1) = (SELECTED.$field, RECEIPTS);
            }
        }
    };
    ($($name:ident => $field:ident [$catalogue:ident $(if $requires:ident)?]),*) => {
        $(exports!(@one $catalogue $name => $field);)*
    };
}
#[cfg(not(exact_core_product))]
apple_links!(exports);

#[cfg(all(test, not(any(exact_apple_canvas, exact_core_product))))]
mod tests {
    use super::*;

    #[test]
    fn the_c_constructor_opens_root_by_default() {
        let create: unsafe extern "C" fn() -> *mut c_void = exact_links_create;
        let links = unsafe { FixedRegistry::take(create()) };
        assert!(links.open_at_creation);
    }

    #[test]
    fn the_final_list_row_selects_the_seek_entry() {
        for seek_last in [true, false] {
            let raw = FixedRegistry::core().into_raw();
            unsafe {
                if seek_last {
                    lists::select(raw);
                    list_seek::select(raw);
                } else {
                    list_seek::select(raw);
                    lists::select(raw);
                }
                let mut registry = FixedRegistry::take(raw);
                registry.keep_selected_entries();
                assert!(registry.lists.is_some(), "a list row installs its feedback");
                assert_eq!(
                    registry.seek.is_some(),
                    seek_last,
                    "seek row last: {seek_last}"
                );
            }
        }
    }

    #[test]
    fn the_final_request_record_selects_the_reply_entry() {
        let clear = |registry: &mut Registry| registry.linked.0.requests = None;
        for requests_last in [true, false] {
            let mut registry = FixedRegistry::core();
            if requests_last {
                clear(&mut registry);
                registry.select_requests();
            } else {
                registry.select_requests();
                clear(&mut registry);
            }
            registry.keep_selected_entries();
            assert_eq!(
                registry.reply.is_some(),
                requests_last,
                "requests row last: {requests_last}"
            );
        }
    }

    #[test]
    fn select_lists_after_core_links_installs_row_pairs() {
        // The generator selects list rows after every core row, which selects receipts.
        let raw = FixedRegistry::core().into_raw();
        unsafe {
            format::select(raw);
            lists::select(raw);
            let registry = FixedRegistry::take(raw);
            assert!(std::ptr::fn_addr_eq(registry.linked.1, ROW_PAIRS));
        }
        let plain = FixedRegistry::core().into_raw();
        unsafe {
            format::select(plain);
            let registry = FixedRegistry::take(plain);
            assert!(std::ptr::fn_addr_eq(registry.linked.1, RECEIPTS));
        }
    }
}
