// Registry names and their fields in the engine's typed link record.
macro_rules! apple_links {
    (@required $links:ident, $field:ident [$catalogue:ident $(if $requires:ident)?]) => {
        $links.$field$(.filter(|link| link.$requires()))?.is_some()
    };
    ($emit:ident) => { $emit! {
        requests => requests [request],
        requests_account => requests [request if classifies_accounts],
        transport => transport [request],
        router => router [core],
        lists => lists [core],
        list_seek => lists [core if has_seek],
        canvas => canvas [core], format => format [core],
        geometry => geometry [core], surface => surface_answer [core], keyframes => keyframes [core],
        components => components [core]
    } };
}
