//! Drift's validated Vulkan manifest from the shader census.

pub fn manifest() -> Vec<u8> {
    include_str!("drift-vulkan.hex")
        .lines()
        .flat_map(|line| {
            (0..line.len()).step_by(2).map(move |at| {
                u8::from_str_radix(&line[at..at + 2], 16).expect("a hex byte of the Drift manifest")
            })
        })
        .collect()
}
