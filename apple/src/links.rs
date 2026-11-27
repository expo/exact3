use exact_engine_interim::{
    Answering, Declared, Linked, Links, ReplyEntry, SeekDriver, SelectedLinks, RECEIPTS, WALK,
};
use std::ffi::c_void;
include!("../link_table.rs");
/// Each archive constructs and consumes a registry for one engine source.
#[repr(C)]
pub struct Registry<S: Answering = Declared> {
    pub linked: Linked,
    reply: Option<ReplyEntry<S>>,
    seek: Option<SeekDriver<S>>,
}

pub type FixedRegistry = Registry<Declared>;

impl<S: Answering> Registry<S> {
    pub fn new(linked: Linked) -> Self {
        Self {
            linked,
            reply: None,
            seek: None,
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
        SelectedLinks::from_registry(self.linked, self.reply, self.seek)
    }

    fn keep_selected_entries(&mut self) {
        if self.reply.is_some() && self.linked.0.requests.is_none() {
            self.reply = None;
        }
        if self.seek.is_some() && !self.linked.0.lists.is_some_and(|lists| lists.has_seek()) {
            self.seek = None;
        }
    }

    pub fn select_requests(&mut self) {
        self.linked.0.requests = SELECTED.requests;
        #[cfg(not(exact_apple_canvas))]
        {
            self.reply = Some(ReplyEntry::LINKED);
        }
    }

    pub fn select_seek(&mut self) {
        self.linked.0.lists = SELECTED.lists;
        self.linked.1 = RECEIPTS;
        #[cfg(not(exact_apple_canvas))]
        {
            self.seek = Some(SelectedLinks::<S>::SEEK);
        }
    }
}

/// The core links, publishing by walking.
///
/// # Safety
/// Transfer the returned link selection once to exact_session_create.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_links_create() -> *mut c_void {
    FixedRegistry::core().into_raw()
}
/// What each optional link selects: the runner's, except the router, which is the engine's
/// checked router (a URL the location table refuses is a refused turn).
const SELECTED: Links = Links {
    router: Some(exact_engine_interim::checked_router),
    ..Links::ALL
};
// The registry has no row for the publisher yet, so each optional link selects receipts with
// it; a plan that changes its screen with the core alone publishes by walking until it does.
macro_rules! exports {
    (@value $field:ident) => { SELECTED.$field };
    (@value $field:ident = $value:path) => { Some(&$value) };
    (@one request requests => requests) => {
        #[cfg(test)]
        pub mod requests {
            use super::*;
            pub unsafe fn select(raw: *mut c_void) {
                (*raw.cast::<FixedRegistry>()).select_requests();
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
    (@one core list_seek => lists) => {
        pub mod list_seek {
            use super::*;
            /// # Safety
            /// Selection belongs to the fixed archive and is live and exclusive.
            #[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), export_name = "exact_links_list_seek")]
            pub unsafe extern "C" fn select(raw: *mut c_void) {
                (*raw.cast::<FixedRegistry>()).select_seek();
            }
        }
    };
    (@one core $name:ident => $field:ident $(= $value:path)?) => {
        pub mod $name {
            use super::*;
            /// # Safety
            /// Selection is live and exclusive, before transfer to create.
            #[export_name = concat!("exact_links_", stringify!($name))]
            pub unsafe extern "C" fn select(raw: *mut c_void) {
                // Every archive registry has Linked as its first field.
                let selection = &mut *raw.cast::<Linked>();
                (selection.0.$field, selection.1) = (exports!(@value $field $(= $value)?), RECEIPTS);
            }
        }
    };
    ($($name:ident => $field:ident [$catalogue:ident $(if $requires:ident)? $(= $value:path)?]),*) => {
        $(exports!(@one $catalogue $name => $field $(= $value)?);)*
    };
}
apple_links!(exports);

#[cfg(all(test, not(exact_apple_canvas)))]
mod tests {
    use super::*;

    #[test]
    fn the_final_list_row_selects_the_seek_entry() {
        for seek_last in [true, false] {
            let raw = Registry::<Declared>::core().into_raw();
            unsafe {
                if seek_last {
                    lists::select(raw);
                    list_seek::select(raw);
                } else {
                    list_seek::select(raw);
                    lists::select(raw);
                }
                let mut registry = Registry::<Declared>::take(raw);
                registry.keep_selected_entries();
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
            let mut registry = Registry::<Declared>::core();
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
}
