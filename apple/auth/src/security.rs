//! The Security framework behind [`SecOps`]. Every query names the data protection Keychain,
//! the only one on iOS, so on a Mac a process without a Keychain entitlement is refused with
//! `errSecMissingEntitlement` and never reaches a login Keychain that could ask the person.

use crate::{Item, SecOps};
use std::ffi::c_void;
use std::ptr::null;

type CFTypeRef = *const c_void;
type CFIndex = isize;

const UTF8: u32 = 0x0800_0100;
const SUCCESS: i32 = 0;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFBooleanTrue: CFTypeRef;
    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        len: CFIndex,
        encoding: u32,
        external: u8,
    ) -> CFTypeRef;
    fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, len: CFIndex) -> CFTypeRef;
    fn CFDataGetLength(data: CFTypeRef) -> CFIndex;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
    fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFRelease(value: CFTypeRef);
    #[cfg(test)]
    fn CFDictionaryGetValue(dictionary: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
}

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecClass: CFTypeRef;
    static kSecClassGenericPassword: CFTypeRef;
    static kSecAttrService: CFTypeRef;
    static kSecAttrAccount: CFTypeRef;
    static kSecAttrAccessible: CFTypeRef;
    static kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly: CFTypeRef;
    static kSecUseDataProtectionKeychain: CFTypeRef;
    static kSecValueData: CFTypeRef;
    static kSecReturnData: CFTypeRef;
    static kSecMatchLimit: CFTypeRef;
    static kSecMatchLimitOne: CFTypeRef;
    fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> i32;
    fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> i32;
    fn SecItemUpdate(query: CFTypeRef, attributes: CFTypeRef) -> i32;
    fn SecItemDelete(query: CFTypeRef) -> i32;
}

/// A Core Foundation object this module created, released when it drops.
struct Owned(CFTypeRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `Owned` holds the one reference its create call returned.
            unsafe { CFRelease(self.0) }
        }
    }
}

fn string(text: &str) -> Owned {
    // SAFETY: the bytes are valid for their length; the result is owned.
    Owned(unsafe { CFStringCreateWithBytes(null(), text.as_ptr(), text.len() as _, UTF8, 0) })
}

fn data(bytes: &[u8]) -> Owned {
    // SAFETY: the bytes are valid for their length; the result is owned.
    Owned(unsafe { CFDataCreate(null(), bytes.as_ptr(), bytes.len() as _) })
}

fn dictionary(pairs: &[(CFTypeRef, CFTypeRef)]) -> Owned {
    let (keys, values): (Vec<_>, Vec<_>) = pairs.iter().copied().unzip();
    // SAFETY: both arrays hold `pairs.len()` live objects, which the dictionary retains.
    Owned(unsafe {
        CFDictionaryCreate(
            null(),
            keys.as_ptr(),
            values.as_ptr(),
            pairs.len() as _,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        )
    })
}

fn status(code: i32) -> Result<(), i32> {
    if code == SUCCESS {
        Ok(())
    } else {
        Err(code)
    }
}

/// What an update writes: the value, and the protection class an add gives, so an item made
/// earlier under a class that migrates to another device takes this one with its new value.
fn change(value: &Owned) -> Owned {
    // SAFETY: the framework's constants are immutable statics.
    dictionary(unsafe {
        &[
            (kSecValueData, value.0),
            (
                kSecAttrAccessible,
                kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            ),
        ]
    })
}

/// Updates `item` to `bytes` through `call`, which takes the query and the attributes as
/// `SecItemUpdate` does, both live for the call.
fn update_with(
    item: Item,
    bytes: &[u8],
    call: impl FnOnce(CFTypeRef, CFTypeRef) -> i32,
) -> Result<(), i32> {
    let value = data(bytes);
    let query = Security::query(item, &[]);
    let change = change(&value);
    status(call(query.0, change.0))
}

/// The real Keychain.
#[derive(Clone, Copy, Debug, Default)]
pub struct Security;

impl Security {
    /// The item's query, `extra` appended.
    fn query(item: Item, extra: &[(CFTypeRef, CFTypeRef)]) -> Owned {
        let (service, account) = (string(item.service), string(item.account));
        // SAFETY: the framework's constants are immutable statics.
        let mut pairs = unsafe {
            vec![
                (kSecClass, kSecClassGenericPassword),
                (kSecAttrService, service.0),
                (kSecAttrAccount, account.0),
                (kSecUseDataProtectionKeychain, kCFBooleanTrue),
            ]
        };
        pairs.extend_from_slice(extra);
        dictionary(&pairs)
    }
}

impl SecOps for Security {
    fn copy(&self, item: Item) -> Result<Vec<u8>, i32> {
        // SAFETY: the framework's constants are immutable statics.
        let query = Self::query(item, unsafe {
            &[
                (kSecReturnData, kCFBooleanTrue),
                (kSecMatchLimit, kSecMatchLimitOne),
            ]
        });
        let mut found: CFTypeRef = null();
        // SAFETY: `query` is a live dictionary; a success returns one owned data object.
        status(unsafe { SecItemCopyMatching(query.0, &mut found) })?;
        let found = Owned(found);
        // SAFETY: `found` is the data object the query returned.
        Ok(unsafe {
            let len = CFDataGetLength(found.0) as usize;
            if len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(CFDataGetBytePtr(found.0), len).to_vec()
            }
        })
    }

    fn add(&self, item: Item, bytes: &[u8]) -> Result<(), i32> {
        let value = data(bytes);
        // SAFETY: the framework's constants are immutable statics.
        let attributes = Self::query(item, unsafe {
            &[
                (kSecValueData, value.0),
                (
                    kSecAttrAccessible,
                    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
                ),
            ]
        });
        // SAFETY: `attributes` is a live dictionary and no result is asked for.
        status(unsafe { SecItemAdd(attributes.0, std::ptr::null_mut()) })
    }

    fn update(&self, item: Item, bytes: &[u8]) -> Result<(), i32> {
        // SAFETY: `update_with` hands over two live dictionaries.
        update_with(item, bytes, |query, change| unsafe {
            SecItemUpdate(query, change)
        })
    }

    fn delete(&self, item: Item) -> Result<(), i32> {
        let query = Self::query(item, &[]);
        // SAFETY: `query` is a live dictionary.
        status(unsafe { SecItemDelete(query.0) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Update = fn(Item, &[u8], &mut dyn FnMut(CFTypeRef, CFTypeRef) -> i32) -> Result<(), i32>;

    /// Whether `update` hands the call attributes that write the value and keep the item on this
    /// device, readable after first unlock, for a query that names the item in the data
    /// protection Keychain.
    fn protects(update: Update) -> bool {
        let item = Item {
            service: "com.exact.notebook/exact.secrets",
            account: "auth.slot.1",
        };
        let mut seen = None;
        let answered = update(item, b"token", &mut |query, change| {
            // SAFETY: the call's dictionaries are live and the keys are the framework's.
            seen = Some(unsafe {
                let value = CFDictionaryGetValue(change, kSecValueData);
                let bytes = std::slice::from_raw_parts(
                    CFDataGetBytePtr(value),
                    CFDataGetLength(value) as usize,
                );
                bytes == b"token"
                    && CFDictionaryGetValue(change, kSecAttrAccessible)
                        == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
                    && CFDictionaryGetValue(query, kSecUseDataProtectionKeychain) == kCFBooleanTrue
                    && CFDictionaryGetValue(query, kSecValueData).is_null()
            });
            SUCCESS
        });
        answered == Ok(()) && seen == Some(true)
    }

    #[test]
    fn an_update_keeps_the_item_on_this_device() {
        assert!(protects(|item, bytes, call| update_with(item, bytes, call)));
    }

    #[test]
    fn seeded_an_update_of_the_value_alone_is_caught() {
        fn value_alone(
            item: Item,
            bytes: &[u8],
            call: &mut dyn FnMut(CFTypeRef, CFTypeRef) -> i32,
        ) -> Result<(), i32> {
            let (value, query) = (data(bytes), Security::query(item, &[]));
            // SAFETY: the framework's constant is an immutable static.
            let change = dictionary(unsafe { &[(kSecValueData, value.0)] });
            status(call(query.0, change.0))
        }
        assert!(!protects(value_alone));
    }
}
