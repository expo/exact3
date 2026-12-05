//! Link registry for Apple session archives over [`exact_core_engine::CoreEngine`].
use exact_core_plan::Links;
use exact_style_api::metrics::Column;
use std::ffi::c_void;

#[cfg(not(exact_core_product))]
include!("../link_table.rs");

/// Selection flags constructed by an archive's generated registry and consumed once at boot.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Registry {
    pub open_at_creation: bool,
    pub access_state: bool,
    pub requests: bool,
    pub transport: bool,
    pub lists: bool,
    pub seek: bool,
}

pub type FixedRegistry = Registry;

impl Registry {
    pub fn core() -> Self {
        Self {
            open_at_creation: true,
            access_state: false,
            requests: false,
            transport: false,
            lists: false,
            seek: false,
        }
    }

    pub fn all() -> Self {
        Self {
            open_at_creation: true,
            access_state: true,
            requests: true,
            transport: true,
            lists: true,
            seek: true,
        }
    }

    pub fn into_raw(self) -> *mut c_void {
        Box::into_raw(Box::new(self)).cast()
    }

    /// # Safety
    /// The pointer owns a live registry from this archive and transfers once.
    pub unsafe fn take(raw: *mut c_void) -> Self {
        if raw.is_null() {
            Self::core()
        } else {
            *Box::from_raw(raw.cast())
        }
    }

    pub fn core_links(self) -> Links {
        let mut links = exact_core_link::dynamic(Column::Web);
        if !self.access_state {
            links.columns = None;
        }
        links
    }

    pub fn select_requests(&mut self) {
        self.requests = true;
    }

    pub fn select_lists(&mut self) {
        self.lists = true;
    }

    pub fn select_seek(&mut self) {
        self.lists = true;
        self.seek = true;
    }

    /// Select the transport link on any archive registry.
    ///
    /// # Safety
    /// Selection is live and exclusive, before transfer to create.
    pub unsafe fn select_transport_raw(raw: *mut c_void) {
        if !raw.is_null() {
            (*raw.cast::<Registry>()).transport = true;
        }
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::all()
    }
}

/// # Safety
/// Transfer the returned link selection once to `exact_session_create`.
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
    (@one request $name:ident => $field:ident) => {
        #[cfg(test)]
        pub mod $name {
            use super::*;
            pub unsafe fn select(raw: *mut c_void) {
                Registry::select_transport_raw(raw);
            }
        }
    };
    (@one core lists => lists) => { exports!(@list lists select_lists); };
    (@one core list_seek => lists) => { exports!(@list list_seek select_seek); };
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
            pub unsafe extern "C" fn select(_raw: *mut c_void) {}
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
    fn list_and_seek_rows_record_selection() {
        let raw = FixedRegistry::core().into_raw();
        unsafe {
            lists::select(raw);
            list_seek::select(raw);
            let registry = FixedRegistry::take(raw);
            assert!(registry.lists);
            assert!(registry.seek);
        }
    }
}
