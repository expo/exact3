/// The last count of `first`, `first + 1`, ... the engine accepts through its public
/// interface. The next count must be refused, so a widened engine widens the sweep;
/// an engine that accepts `limit` is refused, as is one that refuses `first`.
pub fn accepted_up_to(
    first: u32,
    limit: u32,
    accepts: impl Fn(u32) -> bool,
) -> Result<u32, String> {
    if !accepts(first) {
        return Err(format!(
            "the engine refuses {first}; fix: the census's first count"
        ));
    }
    let mut n = first;
    while accepts(n + 1) {
        n += 1;
        if n >= limit {
            return Err(format!(
                "the engine accepts {n}; fix: bound the census's sweep"
            ));
        }
    }
    Ok(n)
}
