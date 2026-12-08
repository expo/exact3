pub(super) fn loader_links() -> String {
    let mut source = include_str!("LoaderHost.swift").to_owned();
    // This fixture compiles the image loader and view without a session.
    exact_apple_tool::build::emit_image_loader_hooks(&mut source);
    source
}
