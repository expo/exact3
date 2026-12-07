pub fn is_unused_output_warning(message: &str) -> bool {
    message
        .strip_prefix("WARNING: ")
        .is_some_and(|warning| warning.contains("[ WARNING-Shader-OutputNotConsumed ]"))
}
