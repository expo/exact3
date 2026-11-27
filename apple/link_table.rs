// Registry names and their fields in the engine's typed link record.
macro_rules! apple_links {
    (@required $links:ident, $field:ident [$catalogue:ident $(if $requires:ident)? $(= $value:path)?]) => {
        $links.$field$(.filter(|link| link.$requires()))?.is_some()
    };
    ($emit:ident) => { $emit! {
        requests => requests [request], transport => transport [request],
        router => router [core],
        lists => lists [core = exact_engine_interim::LISTS_WITHOUT_SEEK],
        list_seek => lists [core if has_seek],
        canvas => canvas [core], format => format [core],
        geometry => geometry [core], surface => surface_answer [core], keyframes => keyframes [core]
    } };
}
