#![deny(unsafe_code)]
#![cfg_attr(not(feature = "default"), allow(dead_code, unused_imports, unused_variables, unused_mut))]

include!(concat!(env!("OUT_DIR"), "/source/src/exports.rs"));
