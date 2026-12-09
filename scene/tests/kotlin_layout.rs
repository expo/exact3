#![cfg(exact_scene_colours)]

#[allow(dead_code)]
#[path = "../build.rs"]
mod generator;

use exact_scene::*;
use std::fs;

#[path = "kotlin_layout/drift.rs"]
mod drift;
#[path = "kotlin_layout/jvm.rs"]
mod jvm;
#[path = "kotlin_layout/review.rs"]
mod review;

fn runtime() -> generator::Runtime {
    generator::Runtime {
        admission: cfg!(exact_scene_admission),
        native: cfg!(exact_native),
        typography: cfg!(exact_typography),
        images: cfg!(exact_canvas_images),
        vectors: cfg!(exact_vectors),
        tier2_text: cfg!(exact_tier2_text),
    }
}

fn catalogue() -> serde_json::Value {
    generator::selected_android(generator::read_table("tables/scene.json"), &runtime())
}

fn kotlin() -> (String, String) {
    generator::android_reader_from_source(generator::read_table("tables/scene.json"), &runtime())
}
