use exact_game_fx::*;
mod corpus;

mod fast {
    use super::*;
    effects! { pub STREAM = Effect::rate(40000.0).life(1); }
}
mod burst {
    use super::*;
    effects! { pub SPARKS = Effect::burst(24).life(1); }
}
fn same(
    a: Result<Prepared, Refusal>,
    b: Result<Prepared, Refusal>,
    change: impl FnOnce(&mut Vec<[u8; 192]>),
) -> (usize, usize) {
    match (a, b) {
        (Ok(a), Ok(b)) => {
            let (a, mut bytes) = a.into_parts();
            let (b, expected) = b.into_parts();
            assert_eq!(a.rows(), b.rows(), "table rows");
            change(&mut bytes);
            assert_eq!(bytes, expected, "all 192 payload bytes");
            (bytes.len(), 0)
        }
        (Err(a), Err(b)) => {
            assert_eq!(a, b, "refusal code, effect, field and remedy");
            (0, 1)
        }
        (a, b) => panic!("acceptance differs: {a:?}, {b:?}"),
    }
}
fn unspecified(mut rate: impl FnMut(u32) -> u32) {
    for hz in [120, 30, 60, 144] {
        for rows in [fast::EFFECTS, burst::EFFECTS] {
            same(rows.compile(rate(hz), 1), rows.compile(hz, 1), |_| {});
        }
    }
    assert_eq!((fast::STREAM, burst::SPARKS), (Id(0), Id(0)));
}
#[test]
fn unspecified_rates_use_the_installation_rate() {
    unspecified(|hz| hz);
}
#[test]
fn declared_rate_refuses_another_installation_rate() {
    mod stream {
        use super::*;
        effects! { hz: 120; pub STREAM = Effect::rate(40000.0).life(1); }
    }
    mod burst {
        use super::*;
        effects! { hz: 120; pub SPARKS = Effect::burst(24).life(1); }
    }
    assert_eq!((stream::STREAM, burst::SPARKS), (Id(0), Id(0)));
    for (content, effect) in [(stream::EFFECTS, "STREAM"), (burst::EFFECTS, "SPARKS")] {
        same(
            content.compile(120, 1),
            (&**content).compile(120, 1),
            |_| {},
        );
        assert_eq!(
            content.compile(60, 1).unwrap_err(),
            Refusal {
                code: "FX00",
                effect,
                field: "hz",
                fix: "declare effects at this tick rate",
            }
        );
    }
}
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "acceptance differs")]
fn seeded_implicit_sixty_is_refused() {
    unspecified(|_| 60);
}

const RATES: [u32; 4] = [30, 60, 120, 144];
const fn constants(hz: u32) -> [Result<Constants<1>, Refusal>; corpus::COUNT] {
    let rows = corpus::definitions(hz);
    let mut compiled = [const {
        Err(Refusal {
            code: "",
            effect: "",
            field: "",
            fix: "",
        })
    }; corpus::COUNT];
    let mut at = 0;
    while at < rows.len() {
        compiled[at] = Constants::new([rows[at]], hz);
        at += 1;
    }
    compiled
}
static COMPILED: [[Result<Constants<1>, Refusal>; corpus::COUNT]; 4] =
    [constants(30), constants(60), constants(120), constants(144)];
fn corpus_check(mut change: impl FnMut(&mut Vec<[u8; 192]>)) -> (usize, usize) {
    let (mut payloads, mut refusals) = (0, 0);
    for (rate, hz) in RATES.into_iter().enumerate() {
        for (at, row) in corpus::definitions(hz).into_iter().enumerate() {
            for cells in [0, 1, 4, 8] {
                let constant = match &COMPILED[rate][at] {
                    Ok(c) => c.compile(hz, cells),
                    Err(r) => Err(r.clone()),
                };
                let runtime = [row].as_slice().compile(hz, cells);
                let (p, r) = same(constant, runtime, &mut change);
                payloads += p;
                refusals += r;
            }
        }
    }
    (payloads, refusals)
}
#[test]
fn constant_and_runtime_paths_agree_over_the_corpus() {
    let (payloads, refusals) = corpus_check(|_| {});
    println!("definitions={} rates=4 atlas_sizes=4 payloads={payloads} payload_bytes={} refusals={refusals}", corpus::COUNT, payloads * 192);
    assert!(payloads > 0 && refusals > 0);
}
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "all 192 payload bytes")]
fn seeded_constant_payload_byte_is_refused() {
    corpus_check(|bytes| bytes[0][191] ^= 1);
}
