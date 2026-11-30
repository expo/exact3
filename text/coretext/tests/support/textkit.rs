//! TextKit 2, the platform's own text stack, laying out an attributed string
//! in a container of one width: the judge of the adapter's lines. Public
//! classes and selectors only, through the Objective-C runtime.
use exact_text_coretext::ffi::{sys::*, CfAttributedString};
use std::ffi::{c_char, c_void, CStr};

type Id = *mut c_void;
type Sel = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    origin: CGPoint,
    size: CGSize,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Range {
    location: usize,
    length: usize,
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {}
#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
}
#[link(name = "CoreText", kind = "framework")]
extern "C" {
    fn CTParagraphStyleGetValueForSpecifier(
        style: CFTypeRef,
        spec: u32,
        size: usize,
        value: *mut c_void,
    ) -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFAttributedStringGetAttribute(
        string: CFTypeRef,
        location: CFIndex,
        name: CFTypeRef,
        range: *mut CFRange,
    ) -> CFTypeRef;
}

/// Sends a message whose result comes back in registers.
macro_rules! send {
    ($ret:ty; $object:expr, $selector:literal $(, $argument:expr => $kind:ty)*) => {{
        let call: unsafe extern "C" fn(Id, Sel $(, $kind)*) -> $ret =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        call($object, sel_registerName(concat!($selector, "\0").as_ptr().cast()) $(, $argument)*)
    }};
}

/// # Safety
/// `object` is alive and `selector` names a public method of it that takes
/// no argument and returns a rectangle.
unsafe fn rect(object: Id, selector: &CStr) -> Rect {
    let selector = sel_registerName(selector.as_ptr());
    #[cfg(target_arch = "x86_64")]
    {
        let mut out = Rect::default();
        let call: unsafe extern "C" fn(*mut Rect, Id, Sel) =
            std::mem::transmute(objc_msgSend_stret as unsafe extern "C" fn());
        call(&mut out, object, selector);
        out
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let call: unsafe extern "C" fn(Id, Sel) -> Rect =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        call(object, selector)
    }
}

/// # Safety
/// `class` names a public class whose `init` takes no argument; the caller
/// owns the result.
unsafe fn new(class: &CStr) -> Id {
    let class = objc_getClass(class.as_ptr());
    assert!(!class.is_null(), "a public class is missing");
    send!(Id; send!(Id; class, "alloc"), "init")
}

/// One line TextKit 2 laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct PlatformLine {
    /// The line's range in the string, in UTF-16 units.
    pub range: std::ops::Range<usize>,
    pub top: f64,
    pub height: f64,
    pub width: f64,
    /// The baseline's distance below the line's top.
    pub baseline: f64,
}

/// One attributed string held by TextKit 2, laid out at any width.
pub struct Laid {
    storage: Id,
    manager: Id,
    container: Id,
}

impl Laid {
    pub fn new(string: &CfAttributedString) -> Self {
        let length = string.units();
        // SAFETY: `string` lives through the block and is toll-free bridged
        // to the class whose initialiser copies it; every other object is
        // made here, sent only public selectors with the argument types
        // their headers declare, and released or kept in `Self`.
        unsafe {
            let string = string.as_ptr();
            let pool = new(c"NSAutoreleasePool");
            let class = objc_getClass(c"NSMutableAttributedString".as_ptr());
            let text: Id = send!(Id; send!(Id; class, "alloc"),
                "initWithAttributedString:", string.cast_mut() => Id);
            // A Core Text paragraph style is not an `NSParagraphStyle`;
            // TextKit reads the same three settings from one.
            let name = kCTParagraphStyleAttributeName;
            let style = if length > 0 {
                CFAttributedStringGetAttribute(string, 0, name, std::ptr::null_mut())
            } else {
                std::ptr::null()
            };
            if !style.is_null() {
                let mut direction = 0i8;
                let mut interval = 0f64;
                let read = |spec, size, value: *mut c_void| {
                    assert!(CTParagraphStyleGetValueForSpecifier(
                        style, spec, size, value
                    ))
                };
                let writing = kCTParagraphStyleSpecifierBaseWritingDirection;
                read(writing, 1, (&raw mut direction).cast());
                let tabs = kCTParagraphStyleSpecifierDefaultTabInterval;
                read(tabs, 8, (&raw mut interval).cast());
                let paragraph = new(c"NSMutableParagraphStyle");
                send!((); paragraph, "setBaseWritingDirection:", isize::from(direction) => isize);
                send!((); paragraph, "setDefaultTabInterval:", interval => f64);
                let none = send!(Id; objc_getClass(c"NSArray".as_ptr()), "array");
                send!((); paragraph, "setTabStops:", none => Id);
                let all = Range {
                    location: 0,
                    length: length as usize,
                };
                send!((); text, "addAttribute:value:range:",
                    name.cast_mut() => Id, paragraph => Id, all => Range);
                send!((); paragraph, "release");
            }
            let storage = new(c"NSTextContentStorage");
            let manager = new(c"NSTextLayoutManager");
            let class = objc_getClass(c"NSTextContainer".as_ptr());
            let size = CGSize {
                width: 0.,
                height: 0.,
            };
            let container: Id =
                send!(Id; send!(Id; class, "alloc"), "initWithSize:", size => CGSize);
            send!((); container, "setLineFragmentPadding:", 0f64 => f64);
            send!((); manager, "setTextContainer:", container => Id);
            send!((); storage, "addTextLayoutManager:", manager => Id);
            send!((); storage, "setAttributedString:", text => Id);
            send!((); text, "release");
            send!((); pool, "drain");
            Self {
                storage,
                manager,
                container,
            }
        }
    }

    /// The lines in a container `width` wide with no padding (unbounded
    /// when `width` is zero), and the height the layout uses.
    pub fn lines(&self, width: f64) -> (Vec<PlatformLine>, f64) {
        let Self {
            storage,
            manager,
            container,
        } = *self;
        // SAFETY: the three objects are alive while `self` is; each is sent
        // only public selectors with the argument and result types their
        // headers declare, and what they return is read before the pool
        // that owns it drains.
        unsafe {
            let pool = new(c"NSAutoreleasePool");
            send!((); container, "setSize:", CGSize { width, height: 0. } => CGSize);
            let document = send!(Id; manager, "documentRange");
            send!((); manager, "invalidateLayoutForRange:", document => Id);
            send!((); manager, "ensureLayoutForRange:", document => Id);
            let first = send!(Id; document, "location");
            let last = send!(Id; document, "endLocation");
            let mut out: Vec<PlatformLine> = vec![];
            let mut location = first;
            loop {
                let fragment = send!(Id; manager, "textLayoutFragmentForLocation:", location => Id);
                if fragment.is_null() {
                    break;
                }
                let element = send!(Id; fragment, "rangeInElement");
                let offset = send!(isize; storage, "offsetFromLocation:toLocation:",
                    first => Id, send!(Id; element, "location") => Id)
                    as usize;
                if out.last().is_some_and(|line| line.range.start >= offset) {
                    break;
                }
                let frame = rect(fragment, c"layoutFragmentFrame");
                let fragments = send!(Id; fragment, "textLineFragments");
                for i in 0..send!(usize; fragments, "count") {
                    let line = send!(Id; fragments, "objectAtIndex:", i => usize);
                    let range = send!(Range; line, "characterRange");
                    let bounds = rect(line, c"typographicBounds");
                    let origin = send!(CGPoint; line, "glyphOrigin");
                    // A text that ends in a line feed gets an empty line
                    // fragment for the insertion point; it holds no text.
                    if range.length > 0 {
                        let start = offset + range.location;
                        out.push(PlatformLine {
                            range: start..start + range.length,
                            top: frame.origin.y + bounds.origin.y,
                            height: bounds.size.height,
                            width: bounds.size.width,
                            baseline: origin.y,
                        });
                    }
                }
                location = send!(Id; element, "endLocation");
                if send!(isize; location, "compare:", last => Id) >= 0 {
                    break;
                }
            }
            let used = rect(manager, c"usageBoundsForTextContainer").size.height;
            send!((); pool, "drain");
            (out, used)
        }
    }
}

impl Drop for Laid {
    fn drop(&mut self) {
        // SAFETY: `Self` holds the one reference `new` took to each object,
        // and gives each back once.
        unsafe {
            for object in [self.container, self.manager, self.storage] {
                send!((); object, "release");
            }
        }
    }
}
