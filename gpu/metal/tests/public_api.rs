use std::{fs, path::Path};

// The executor uses generated SDK bindings. Raw Objective-C lookup and KVC
// would let a private selector, class or undocumented property escape that boundary.
fn forbidden(src: &str, ffi: bool) -> Option<&'static str> {
    let mut compact: String = src.chars().filter(|c| !c.is_whitespace()).collect();
    if ffi {
        for sdk_call in [
            "$ty::class(),new]",
            "NSString::alloc(),initWithBytes:bytes.as_ptr().cast::<std::ffi::c_void>(),length:bytes.len(),encoding:objc2_foundation::NSUTF8StringEncoding]",
            "error,localizedDescription]",
            "device,name]",
            "drawable,texture]",
            "drawable,layer]",
            "texture,device]",
            "buffer,contents]",
            "d,colorAttachments]",
            "&*colors.ok_or(\"Metalcolorattachmentarrayunavailable\")?,objectAtIndexedSubscript:i]",
            "d,depthAttachment]",
        ] {
            compact = compact.replace(&format!("msg_send![{sdk_call}"), "");
        }
    }
    [
        "_MTL",
        "_CAMetal",
        "CAMetalLayerPrivate",
        "NSClassFromString",
        "NSSelectorFromString",
        "objc_getClass",
        "sel_registerName",
        "sel!(_",
        "sel!{_",
        "sel![_",
        "class!(_",
        "class!{_",
        "class![_",
        "msg_send!",
        "objc_msgSend",
        "objc_lookUpClass",
        "class_getInstanceMethod",
        "\"_",
        "AnyClass::get(",
        "Sel::register(",
        "valueForKey",
        "setValue_forKey",
    ]
    .into_iter()
    .find(|token| compact.contains(token))
}
fn scan(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(&path);
        } else if path.extension().is_some_and(|x| x == "rs") {
            assert_eq!(
                forbidden(
                    &fs::read_to_string(&path).unwrap(),
                    path.ends_with("ffi.rs")
                ),
                None,
                "{}",
                path.display()
            );
        }
    }
}
#[test]
fn executor_uses_public_sdk_bindings() {
    scan(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}
#[test]
fn seeded_private_class_or_selector_is_caught() {
    for src in [
        "_MTLBinaryArchive",
        "sel! ( _secret )",
        "msg_send![layer, _secret]",
        "NSClassFromString(name)",
        "CAMetalLayerPrivate",
        "msg_send![drawable, frame]",
    ] {
        assert!(forbidden(src, true).is_some(), "{src}");
    }
}
