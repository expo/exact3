use exact_core_engine::ShareRequest;

/// Keep a node's full width, including node zero. The finish word is the
/// only one that can present a picker (LLP 1258.001 D3).
pub(super) fn encode(request: ShareRequest<u32>, parts: &mut Vec<(u32, u32)>) -> (u32, u32) {
    if request.url.as_deref() == Some("") {
        return (15, 0);
    }
    let start = request.origin.map_or((53, 0), |node| (10, node));
    for (kind, text) in [(11, request.title), (12, request.text)] {
        parts.extend(text.chars().map(|c| (kind, u32::from(c))));
    }
    if let Some(url) = request.url {
        parts.extend(url.chars().map(|c| (13, u32::from(c))));
    }
    parts.extend(request.pictures.into_iter().map(|node| (14, node)));
    parts.push((15, 1));
    start
}
