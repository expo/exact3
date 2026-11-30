use super::{Limits, Server};

const INCARNATION: u64 = 0x0123_4567_89ab_cdef;
const INSTALLATION: [u8; 16] = [0x4a; 16];
const SMALL: Limits = Limits {
    run: 2,
    kept: 4,
    rows: 2,
    gone: 2,
};

fn hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn exact_packet_fixture() {
    // Derived directly from the packet table and independently computed SHA-256.
    let request = hex(concat!(
        "010123456789abcdef4a4a4a4a4a4a4a4a4a4a4a4a4a4a4a4a",
        "000000000000000000000000000000000000000000000001",
        "044b7ff9cbae9e1b5cc05d15203dca2fbe5cecf4580eb87be8eb323e961c1e7b",
        "0001000700000161000162",
    ));
    let response = hex(concat!(
        "02000123456789abcdef4a4a4a4a4a4a4a4a4a4a4a4a4a4a4a4a",
        "0000000000000000000000000000000100000000000000010000000000000000",
        "044b7ff9cbae9e1b5cc05d15203dca2fbe5cecf4580eb87be8eb323e961c1e7b",
        "00010001610100016200000001000000000000000101",
    ));
    for limits in [Limits::V1, SMALL] {
        let mut server = Server::start(INCARNATION, limits, 0);
        assert_eq!(server.request(&request), [3, 2]);
        server.register(INSTALLATION);
        assert_eq!(server.request(&request), response);
        assert_eq!(server.request(&request), response);
        assert_eq!(read_other(&server.other(&remove("a"))), Some((1, None)));
        let client = Client::new(INSTALLATION);
        let replay = client.packet(1, 0, 1, &[add("a", "b")]);
        assert_eq!(expect_response(&mut server, &replay).images, [removed("a")]);
    }
}

use sha2::{Digest, Sha256};
use std::io::Read;

type Chain = [u8; 32];
type Image = (String, Option<(String, String)>);
type Outcome = (u64, Option<u8>);

#[derive(Debug, PartialEq, Eq)]
struct Response {
    kind: u8,
    incarnation: u64,
    installation: [u8; 16],
    base: u64,
    position: u64,
    frontier: u64,
    acknowledged: u64,
    chain: Chain,
    images: Vec<Image>,
    outcomes: Vec<Outcome>,
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Refusal(u8),
    Response(Response),
}

struct ReplyReader<'a>(&'a [u8]);

impl ReplyReader<'_> {
    fn field<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        self.0.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.field::<1>()?[0])
    }

    fn count(&mut self, max: u16) -> Option<u16> {
        let count = u16::from_be_bytes(self.field()?);
        (count <= max).then_some(count)
    }

    fn number(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.field()?))
    }

    fn text(&mut self, min: u16, max: u16) -> Option<String> {
        let length = self.count(max)?;
        if length < min {
            return None;
        }
        let length = usize::from(length);
        let bytes = self.0.get(..length)?;
        let value = std::str::from_utf8(bytes).ok()?.to_owned();
        self.0 = &self.0[length..];
        Some(value)
    }
}

/// Independently read the response and refusal records of LLP 1203.000 §5.2.
fn read_reply(bytes: &[u8], limits: Limits) -> Option<Reply> {
    let mut reader = ReplyReader(bytes);
    let reply = match reader.byte()? {
        3 => Reply::Refusal(match reader.byte()? {
            reason @ 1..=5 => reason,
            _ => return None,
        }),
        2 => {
            let kind = reader.byte()?;
            if kind > 4 {
                return None;
            }
            let mut response = Response {
                kind,
                incarnation: reader.number()?,
                installation: reader.field()?,
                base: reader.number()?,
                position: reader.number()?,
                frontier: reader.number()?,
                acknowledged: reader.number()?,
                chain: reader.field()?,
                images: Vec::new(),
                outcomes: Vec::new(),
            };
            for _ in 0..reader.count(limits.rows)? {
                let key = reader.text(1, 128)?;
                let image = match reader.byte()? {
                    0 => None,
                    1 => Some((reader.text(0, 64)?, reader.text(0, 256)?)),
                    _ => return None,
                };
                if response
                    .images
                    .last()
                    .is_some_and(|(prior, _)| prior.as_bytes() >= key.as_bytes())
                {
                    return None;
                }
                response.images.push((key, image));
            }
            for _ in 0..reader.count(limits.kept)? {
                let number = reader.number()?;
                let reason = match reader.byte()? {
                    1 => None,
                    2 => match reader.byte()? {
                        reason @ (1..=4 | 6..=7) => Some(reason),
                        _ => return None,
                    },
                    _ => return None,
                };
                if response
                    .outcomes
                    .last()
                    .is_some_and(|(prior, _)| *prior >= number)
                {
                    return None;
                }
                response.outcomes.push((number, reason));
            }
            Reply::Response(response)
        }
        _ => return None,
    };
    reader.0.is_empty().then_some(reply)
}

fn read_other(bytes: &[u8]) -> Option<(u8, Option<u8>)> {
    match *bytes {
        [status @ (0 | 1)] => Some((status, None)),
        [2, reason @ 1..=7] => Some((2, Some(reason))),
        _ => None,
    }
}

fn expect_response(server: &mut Server, packet: &[u8]) -> Response {
    let bytes = server.request(packet);
    match read_reply(&bytes, server.state.limits) {
        Some(Reply::Response(response)) => response,
        other => panic!("expected a response, got {other:?} from {bytes:?}"),
    }
}

fn expect_refusal(server: &mut Server, packet: &[u8], reason: u8) {
    let before = server.clone();
    let bytes = server.request(packet);
    assert_eq!(bytes, [3, reason]);
    assert_eq!(
        read_reply(&bytes, server.state.limits),
        Some(Reply::Refusal(reason))
    );
    assert_eq!(*server, before);
}

fn live(key: &str, title: &str, body: &str) -> Image {
    (key.into(), Some((title.into(), body.into())))
}

fn removed(key: &str) -> Image {
    (key.into(), None)
}

fn text(bytes: &mut Vec<u8>, value: &str) {
    bytes.extend(u16::try_from(value.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(value.as_bytes());
}

fn operation(tag: u8, key: &str, value: Option<&str>) -> Vec<u8> {
    let mut bytes = vec![tag];
    text(&mut bytes, key);
    if let Some(value) = value {
        text(&mut bytes, value);
    }
    bytes
}

fn add(key: &str, title: &str) -> Vec<u8> {
    operation(0, key, Some(title))
}

fn replace(key: &str, title: &str) -> Vec<u8> {
    operation(1, key, Some(title))
}

fn remove(key: &str) -> Vec<u8> {
    operation(2, key, None)
}

fn append(key: &str, value: &str) -> Vec<u8> {
    operation(3, key, Some(value))
}

fn raw_request(
    incarnation: u64,
    installation: [u8; 16],
    base: u64,
    acknowledged: u64,
    first: u64,
    chain: Chain,
    operations: &[Vec<u8>],
) -> Vec<u8> {
    let mut bytes = vec![1];
    bytes.extend(incarnation.to_be_bytes());
    bytes.extend(installation);
    for number in [base, acknowledged, first] {
        bytes.extend(number.to_be_bytes());
    }
    bytes.extend(chain);
    bytes.extend(u16::try_from(operations.len()).unwrap().to_be_bytes());
    for operation in operations {
        bytes.extend(u16::try_from(operation.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(operation);
    }
    bytes
}

fn extend_chain(prior: Chain, operation: &[u8]) -> Chain {
    let operation_hash = Sha256::digest(&[b"numbered/1/operation", operation].concat());
    Sha256::digest(&[prior.as_slice(), operation_hash.as_slice()].concat()).into()
}

/// Test-only copy of a writer's chain from number zero onward, including acknowledged
/// numbers so that delayed packets can be recreated.
struct Client {
    installation: [u8; 16],
    chains: Vec<Chain>,
}

impl Client {
    fn new(installation: [u8; 16]) -> Self {
        let anchor = Sha256::digest(
            &[
                b"numbered/1/chain".as_slice(),
                &installation,
                &INCARNATION.to_be_bytes(),
            ]
            .concat(),
        )
        .into();
        Self {
            installation,
            chains: vec![anchor],
        }
    }

    fn frontier(&self) -> u64 {
        self.chains.len() as u64 - 1
    }

    fn packet(&self, base: u64, ack: u64, first: u64, operations: &[Vec<u8>]) -> Vec<u8> {
        let anchor = self.chains[usize::try_from(first - 1).unwrap()];
        let chain = operations
            .iter()
            .fold(anchor, |chain, op| extend_chain(chain, op));
        raw_request(
            INCARNATION,
            self.installation,
            base,
            ack,
            first,
            chain,
            operations,
        )
    }

    fn send(
        &mut self,
        server: &mut Server,
        base: u64,
        ack: u64,
        operations: &[Vec<u8>],
    ) -> Response {
        let packet = self.packet(base, ack, self.frontier() + 1, operations);
        let response = expect_response(server, &packet);
        assert!(matches!(response.kind, 0 | 3), "{response:?}");
        for op in operations {
            self.chains
                .push(extend_chain(*self.chains.last().unwrap(), op));
        }
        assert_eq!(response.incarnation, INCARNATION);
        assert_eq!(response.installation, self.installation);
        assert_eq!(response.base, base);
        assert_eq!(response.frontier, self.frontier());
        assert_eq!(&response.chain, self.chains.last().unwrap());
        response
    }
}

fn setup(limits: Limits) -> (Server, Client) {
    let mut server = Server::start(INCARNATION, limits, 0);
    server.register(INSTALLATION);
    (server, Client::new(INSTALLATION))
}

fn expect_status(server: &mut Server, packet: &[u8], kind: u8) -> Response {
    let before = server.clone();
    let response = expect_response(server, packet);
    assert_eq!(*server, before);
    assert_eq!(response.kind, kind);
    assert!(response.images.is_empty(), "{response:?}");
    assert!(response.outcomes.is_empty(), "{response:?}");
    response
}

#[test]
fn request_framing_and_run_limit() {
    for limits in [Limits::V1, SMALL] {
        let (mut server, mut client) = setup(limits);
        let empty = client.packet(0, 0, 1, &[]);
        let response = expect_response(&mut server, &empty);
        assert_eq!(
            (response.kind, response.position, response.frontier),
            (0, 0, 0)
        );
        let valid = client.packet(0, 0, 1, &[add("first", "title")]);
        for length in 0..valid.len() {
            expect_refusal(&mut server, &valid[..length], 1);
        }
        for wrong_tag in [0, 2, 3, 255] {
            let mut packet = valid.clone();
            packet[0] = wrong_tag;
            expect_refusal(&mut server, &packet, 1);
        }
        let mut trailing = valid.clone();
        trailing.push(0);
        expect_refusal(&mut server, &trailing, 1);
        for operations in [&[][..], &[vec![]][..]] {
            let first_zero = raw_request(INCARNATION, INSTALLATION, 0, 0, 0, [0; 32], operations);
            expect_refusal(&mut server, &first_zero, 1);
        }
        let first_max_last_max = raw_request(
            INCARNATION,
            INSTALLATION,
            0,
            0,
            u64::MAX,
            [0; 32],
            &[vec![]],
        );
        expect_status(&mut server, &first_max_last_max, 1);
        let first_max_overflow = raw_request(
            INCARNATION,
            INSTALLATION,
            0,
            0,
            u64::MAX,
            [0; 32],
            &[vec![], vec![]],
        );
        expect_refusal(&mut server, &first_max_overflow, 1);
        let empty_near_max = raw_request(INCARNATION, INSTALLATION, 0, 0, u64::MAX, [0; 32], &[]);
        expect_status(&mut server, &empty_near_max, 1);

        let max_operation = add(&"k".repeat(128), &"v".repeat(4_096));
        assert_eq!(max_operation.len(), 4_229);
        let mut oversize = max_operation.clone();
        oversize.push(0);
        let packet = client.packet(0, 0, 1, &[oversize]);
        expect_refusal(&mut server, &packet, 1);

        let full_run = vec![max_operation; usize::from(limits.run)];
        let longest = client.packet(0, 0, 1, &full_run);
        assert_eq!(longest.len(), 83 + usize::from(limits.run) * (2 + 4_229));
        let mut over_run = full_run.clone();
        over_run.push(vec![]);
        let packet = client.packet(0, 0, 1, &over_run);
        expect_refusal(&mut server, &packet, 1);
        let response = client.send(&mut server, 0, 0, &full_run);
        assert_eq!(response.position, u64::from(limits.run));
        let expected: Vec<_> = (1..=u64::from(limits.run)).map(|n| (n, Some(1))).collect();
        assert_eq!(response.outcomes, expected);
        assert!(response.images.is_empty());
        let frontier = client.frontier();
        let zero_length = client.send(&mut server, response.position, frontier, &[vec![]]);
        assert_eq!(zero_length.outcomes, [(frontier + 1, Some(4))]);
    }
}

#[test]
fn request_rows_and_precedence() {
    for limits in [Limits::V1, SMALL] {
        let (mut server, mut client) = setup(limits);
        let mut wrong_peer = raw_request(INCARNATION + 1, INSTALLATION, 1, 0, 1, [0; 32], &[]);
        wrong_peer.push(0);
        expect_refusal(&mut server, &wrong_peer, 1); // Rows 1 and 2.
        wrong_peer.pop();
        expect_refusal(&mut server, &wrong_peer, 2); // Rows 2 and 3.
        let unregistered = raw_request(INCARNATION, [0; 16], 0, 0, 1, [0; 32], &[]);
        expect_refusal(&mut server, &unregistered, 2);

        let future_base_and_gap = raw_request(INCARNATION, INSTALLATION, 1, 0, 2, [0; 32], &[]);
        expect_refusal(&mut server, &future_base_and_gap, 3); // Rows 3 and 4.
        let future_ack_and_gap = raw_request(INCARNATION, INSTALLATION, 0, 1, 2, [0; 32], &[]);
        expect_refusal(&mut server, &future_ack_and_gap, 3);
        let gap = raw_request(INCARNATION, INSTALLATION, 0, 0, 2, [0; 32], &[]);
        assert_eq!(expect_status(&mut server, &gap, 1).chain, client.chains[0]);

        let second = append("a", "body");
        client.send(&mut server, 0, 0, &[add("a", "title"), second.clone()]);
        client.send(&mut server, 2, 1, &[]);
        let ack_above_previous = client.packet(2, 1, 1, &[]);
        expect_refusal(&mut server, &ack_above_previous, 3);

        // Rows 4 and 5 cannot overlap. Use the closest gap, stale, and in-range anchors.
        let gap = raw_request(INCARNATION, INSTALLATION, 0, 0, 4, [0; 32], &[]);
        let stale = raw_request(INCARNATION, INSTALLATION, 0, 0, 1, [0; 32], &[]);
        for (packet, kind) in [(&gap, 1), (&stale, 4)] {
            let answer = expect_status(&mut server, packet, kind);
            assert_eq!(
                (answer.position, answer.frontier, answer.acknowledged),
                (2, 2, 1)
            );
            assert_eq!(
                (answer.incarnation, answer.installation, answer.base),
                (INCARNATION, INSTALLATION, 0)
            );
            assert_eq!(answer.chain, client.chains[2]);
        }
        // The stale packet also has the wrong digest for its archived anchor.
        // Row 6 cannot compute it on the server.
        assert_ne!(client.chains[0], [0; 32]);
        let replay = client.packet(2, 0, 2, &[second]);
        assert_eq!(expect_response(&mut server, &replay).outcomes, [(2, None)]);
        let empty_at_retained_anchor = client.packet(2, 1, 2, &[]);
        let reply = expect_response(&mut server, &empty_at_retained_anchor);
        assert_eq!(
            (reply.kind, reply.frontier, reply.chain),
            (0, 2, client.chains[2])
        );
        assert_eq!(reply.outcomes, [(2, None)]);
        let start_at_frontier = client.packet(2, 1, 3, &[]);
        assert_eq!(expect_response(&mut server, &start_at_frontier).kind, 0);

        let wrong_intermediate = client.packet(2, 1, 2, &[replace("a", "different"), remove("a")]);
        assert_eq!(
            expect_status(&mut server, &wrong_intermediate, 2).frontier,
            2
        );
        let wrong_last = raw_request(INCARNATION, INSTALLATION, 2, 1, 3, [0; 32], &[remove("a")]);
        expect_status(&mut server, &wrong_last, 2);
        let wrong_empty = raw_request(INCARNATION, INSTALLATION, 2, 2, 3, [0; 32], &[]);
        expect_status(&mut server, &wrong_empty, 2);
    }
}

#[test]
fn exhausted_precedes_too_many_and_follows_mismatch() {
    let (mut server, mut client) = setup(SMALL);
    let unchanged = remove("absent");
    for _ in 0..2 {
        client.send(&mut server, 0, 0, &[unchanged.clone(), unchanged.clone()]);
    }

    // Drive the reachable near-overflow case without executing 2^64 events.
    server.state.position = u64::MAX - 1;
    let ops = [vec![], unchanged.clone()];
    let wrong_chain = raw_request(INCARNATION, INSTALLATION, 0, 0, 5, [0; 32], &ops);
    expect_status(&mut server, &wrong_chain, 2); // Rows 6, 7 and 8.
    expect_refusal(&mut server, &client.packet(0, 0, 5, &ops), 5); // Rows 7 and 8.
    expect_refusal(&mut server, &client.packet(0, 2, 5, &ops), 5); // Row 7 only.
    expect_refusal(&mut server, &client.packet(0, 0, 5, &ops[..1]), 4); // Row 8 only.
    let response = client.send(&mut server, 0, 1, &ops[..1]); // Otherwise row 9.
    assert_eq!(response.position, u64::MAX);
    assert_eq!(
        response.outcomes,
        [(2, None), (3, None), (4, None), (5, Some(4))]
    );
    expect_refusal(&mut server, &client.packet(0, 5, 6, &[unchanged]), 5);
    let response = client.send(&mut server, u64::MAX, 5, &[]);
    assert_eq!((response.position, response.acknowledged), (u64::MAX, 5));
    assert!(response.outcomes.is_empty());
}

#[test]
fn last_representable_decision_can_be_made_and_replayed() {
    let (mut server, _) = setup(SMALL);
    // An installation that has acknowledged all of its first MAX - 1 decisions.
    server.state.position = u64::MAX - 1;
    let peer = server.state.installations.get_mut(&INSTALLATION).unwrap();
    peer.acknowledged = u64::MAX - 1;
    peer.anchor = [0xa5; 32];

    let operation = add("last", "note");
    let chain = extend_chain(peer.anchor, &operation);
    let packet = raw_request(
        INCARNATION,
        INSTALLATION,
        u64::MAX - 1,
        u64::MAX - 1,
        u64::MAX,
        chain,
        &[operation],
    );
    let expected = expect_response(&mut server, &packet);
    assert_eq!((expected.position, expected.frontier), (u64::MAX, u64::MAX));
    assert_eq!(expected.chain, chain);
    assert_eq!(expected.outcomes, [(u64::MAX, None)]);
    assert_eq!(expected.images, [live("last", "note", "")]);
    let after = server.clone();
    assert_eq!(expect_response(&mut server, &packet), expected);
    assert_eq!(server, after);

    let ack_max = raw_request(INCARNATION, INSTALLATION, 0, u64::MAX, u64::MAX, chain, &[]);
    expect_refusal(&mut server, &ack_max, 3);
}

#[test]
fn notes_rule_table_and_priority_at_both_doors() {
    let (mut direct, _) = setup(SMALL);
    let (mut numbered, mut client) = setup(SMALL);
    let title = "é".repeat(32);
    let long_title = format!("{title}!");
    let almost_full_body = "é".repeat(127);
    let full_body = format!("{almost_full_body}é");
    let overfull_body = format!("{full_body}!");
    let mut malformed = add("a", &long_title);
    malformed.push(0);
    let cases: &[(_, &[u8], _)] = &[
        (add("a", &title), &[1], Some(live("a", &title, ""))),
        (add("b", ""), &[1], Some(live("b", "", ""))),
        // Malformed wins over title too long, exists and full.
        (malformed, &[2, 4], None),
        // Title too long wins over exists and full. Exists separately wins over full.
        (add("a", &long_title), &[2, 1], None),
        (add("c", &long_title), &[2, 1], None),
        (add("a", &title), &[2, 3], None),
        (add("c", "full"), &[2, 7], None),
        // Title too long wins over missing. Equality applies to a present row.
        (replace("c", &long_title), &[2, 1], None),
        (replace("c", ""), &[2, 2], None),
        (replace("a", &title), &[0], None),
        // Missing wins over both empty and too long. An empty text on a live row is unchanged.
        (append("c", ""), &[2, 2], None),
        (append("c", &overfull_body), &[2, 2], None),
        (append("a", ""), &[0], None),
        (
            append("a", &almost_full_body),
            &[1],
            Some(live("a", &title, &almost_full_body)),
        ),
        (append("a", "é"), &[1], Some(live("a", &title, &full_body))),
        (append("a", ""), &[0], None),
        (append("a", "!"), &[2, 6], None),
        (
            replace("a", "new"),
            &[1],
            Some(live("a", "new", &full_body)),
        ),
        (remove("a"), &[1], Some(removed("a"))),
        (remove("a"), &[0], None),
        (append("a", ""), &[2, 2], None),
        (replace("a", ""), &[2, 2], None),
        (add("a", ""), &[1], Some(live("a", "", ""))),
    ];

    let mut direct_base = 0;
    for (operation, expected_status, image) in cases {
        let before = direct.clone();
        let status = direct.other(operation);
        assert_eq!(status, *expected_status, "{operation:?}");
        let (status, reason) = read_other(&status).unwrap();
        if status != 1 {
            assert_eq!(direct, before);
        }
        let poll = client.packet(direct_base, 0, 1, &[]);
        let direct_answer = expect_response(&mut direct, &poll);
        assert_eq!(direct_answer.position, direct_base + u64::from(status == 1));
        assert_eq!(&direct_answer.images, image.as_slice());
        assert!(direct_answer.outcomes.is_empty());
        direct_base = direct_answer.position;

        let number_before = client.frontier();
        let answer = client.send(
            &mut numbered,
            number_before,
            number_before,
            std::slice::from_ref(operation),
        );
        assert_eq!(answer.position, number_before + 1);
        assert_eq!(&answer.images, image.as_slice());
        assert_eq!(answer.outcomes, [(number_before + 1, reason)]);
    }
}

#[test]
fn strict_operation_framing_and_text_bounds() {
    let (mut server, mut client) = setup(Limits::V1);
    let key_at_max = "é".repeat(64);
    let key_over_max = format!("{key_at_max}x");
    let max_value = "x".repeat(4_096);
    let long_value = format!("{max_value}x");
    assert_eq!(server.other(&add("k", "")), [1]);
    assert_eq!(server.other(&add(&key_at_max, "")), [1]);
    let exact_key = client.packet(1, 0, 1, &[]);
    assert_eq!(
        expect_response(&mut server, &exact_key).images,
        [live(&key_at_max, "", "")]
    );

    let mut malformed = vec![
        vec![255, 0, 1, b'k'],
        remove(""),
        remove(&key_over_max),
        vec![2, 0, 1, 0xff],
        vec![0, 0, 1, b'k', 0, 1, 0xff],
        vec![1, 0, 1, b'k', 0, 1, 0xff],
        vec![3, 0, 1, b'k', 0, 1, 0xff],
        add("k", &long_value),
        replace("k", &long_value),
        append("k", &long_value),
    ];
    for valid in [
        add("k", "v"),
        replace("k", "v"),
        remove("k"),
        append("k", "v"),
    ] {
        malformed.extend((0..valid.len()).map(|length| valid[..length].to_vec()));
        let mut trailing = valid;
        trailing.push(0);
        malformed.push(trailing);
    }
    assert!(malformed.len() < usize::from(Limits::V1.run));
    let before = server.clone();
    for operation in &malformed {
        assert_eq!(server.other(operation), [2, 4]);
        assert_eq!(server, before);
    }
    let response = client.send(&mut server, 2, 0, &malformed);
    assert_eq!(response.position, 2 + malformed.len() as u64);
    assert!(response.images.is_empty());
    let expected: Vec<_> = (1..=malformed.len() as u64)
        .map(|number| (number, Some(4)))
        .collect();
    assert_eq!(response.outcomes, expected);

    let at_bound = [
        add("k", &max_value),
        replace("k", &max_value),
        append("k", &max_value),
    ];
    for (operation, reason) in at_bound.iter().zip([1, 1, 6]) {
        assert_eq!(server.other(operation), [2, reason]);
    }
    let ack = client.frontier();
    let response = client.send(&mut server, response.position, ack, &at_bound);
    assert_eq!(
        response.outcomes,
        [(ack + 1, Some(1)), (ack + 2, Some(1)), (ack + 3, Some(6))]
    );
}

#[test]
fn text_order_and_equality_use_exact_bytes() {
    let (mut server, client) = setup(Limits::V1);
    let decomposed = "e\u{301}";
    let composed = "é";
    for key in [composed, "z", decomposed, "\0"] {
        assert_eq!(server.other(&add(key, composed)), [1]);
    }
    assert_eq!(server.other(&remove("z")), [1]);
    assert_eq!(server.other(&replace(decomposed, decomposed)), [1]);

    let answer = expect_response(&mut server, &client.packet(0, 0, 1, &[]));
    assert_eq!(answer.position, 6);
    assert_eq!(
        answer.images,
        [
            live("\0", composed, ""),
            live(decomposed, decomposed, ""),
            removed("z"),
            live(composed, composed, "")
        ]
    );
}

#[test]
fn kept_limit_is_checked_after_acknowledging() {
    for limits in [Limits::V1, SMALL] {
        let (mut server, mut client) = setup(limits);
        let op = remove("absent");
        let history = vec![op.clone(); usize::from(limits.kept)];
        let kept = u64::from(limits.kept);
        for run in history.chunks(usize::from(limits.run)) {
            let base = client.frontier();
            let response = client.send(&mut server, base, 0, run);
            assert_eq!(response.position, response.frontier);
            let expected: Vec<_> = (1..=response.frontier)
                .map(|number| (number, None))
                .collect();
            assert_eq!(response.outcomes, expected);
            assert!(response.images.is_empty());
        }

        let next = [op];
        expect_refusal(&mut server, &client.packet(kept + 1, 0, kept + 1, &next), 3);
        expect_refusal(&mut server, &client.packet(kept, 0, kept + 1, &next), 4);
        let response = client.send(&mut server, kept, 1, &next);
        assert_eq!((response.position, response.acknowledged), (kept + 1, 1));
        let expected: Vec<_> = (2..=kept + 1).map(|number| (number, None)).collect();
        assert_eq!(response.outcomes, expected);

        let response = client.send(&mut server, kept + 1, kept + 1, &[]);
        assert_eq!(
            (response.position, response.frontier, response.acknowledged),
            (kept + 1, kept + 1, kept + 1)
        );
        assert!(response.outcomes.is_empty());
    }
}

#[test]
fn row_limit_and_whole_by_owed_count() {
    for limits in [Limits::V1, SMALL] {
        let (mut server, mut client) = setup(limits);
        let keys: Vec<_> = (0..limits.rows).map(|n| format!("r{n:04}")).collect();
        for key in &keys {
            assert_eq!(server.other(&add(key, key)), [1]);
        }
        let expected: Vec<_> = keys.iter().map(|key| live(key, key, "")).collect();
        let poll = client.packet(0, 0, 1, &[]);
        let at_limit = expect_response(&mut server, &poll);
        assert_eq!(
            (at_limit.kind, at_limit.position),
            (0, u64::from(limits.rows))
        );
        assert_eq!(at_limit.images, expected);

        let before = server.clone();
        assert_eq!(server.other(&add("rzzzz", "new")), [2, 7]);
        assert_eq!(server, before);
        assert_eq!(expect_response(&mut server, &poll), at_limit);

        assert_eq!(server.other(&remove(&keys[0])), [1]);
        let whole = client.send(&mut server, 0, 0, &[add("rzzzz", "new")]);
        let expected_whole: Vec<_> = expected[1..]
            .iter()
            .cloned()
            .chain([live("rzzzz", "new", "")])
            .collect();
        assert_eq!(whole.kind, 3);
        assert_eq!(whole.images, expected_whole);
        assert_eq!(whole.outcomes, [(1, None)]);
        // The second original row changed at position 2; skipping it makes exactly ROWS owed.
        let changes = expect_response(&mut server, &client.packet(2, 0, 2, &[]));
        let expected_changes: Vec<_> = [removed(&keys[0])]
            .into_iter()
            .chain(expected_whole[1..].iter().cloned())
            .collect();
        assert_eq!(changes.kind, 0);
        assert_eq!(changes.images, expected_changes);
        assert_eq!(changes.outcomes, whole.outcomes);
    }
}

#[test]
fn gone_limit_and_whole_below_floor() {
    for limits in [Limits::V1, SMALL] {
        let (mut server, mut client) = setup(limits);
        assert_eq!(server.other(&add("survivor", "existing")), [1]);
        let keys: Vec<_> = (0..limits.gone).map(|n| format!("k{n:04}")).collect();
        // Reverse key order makes the oldest removal the last key in byte order.
        for key in keys.iter().rev() {
            assert_eq!(server.other(&add(key, "")), [1]);
            assert_eq!(server.other(&remove(key)), [1]);
        }
        let previously_removed: Vec<_> = keys.iter().map(|key| removed(key)).collect();
        let at_limit = expect_response(&mut server, &client.packet(1, 0, 1, &[]));
        assert_eq!(at_limit.kind, 0);
        assert_eq!(at_limit.images, previously_removed);

        assert_eq!(server.other(&add("fresh", "")), [1]);
        let whole = client.send(&mut server, 2, 0, &[remove("fresh")]);
        assert_eq!(whole.kind, 3);
        assert_eq!(whole.images, [live("survivor", "existing", "")]);
        assert_eq!(whole.outcomes, [(1, None)]);
        // There are just GONE == ROWS owed keys at both bases, so only the floor can cause whole.
        let at_floor = expect_response(&mut server, &client.packet(3, 0, 2, &[]));
        let mut retained = vec![removed("fresh")];
        retained.extend_from_slice(&previously_removed[..keys.len() - 1]);
        assert_eq!(at_floor.kind, 0);
        assert_eq!(at_floor.images, retained);
        assert_eq!(at_floor.outcomes, whole.outcomes);

        assert_eq!(server.other(&add("fresh", "re-added")), [1]);
        let at_floor = expect_response(&mut server, &client.packet(3, 0, 2, &[]));
        retained[0] = live("fresh", "re-added", "");
        assert_eq!(at_floor.images, retained);
        let whole = expect_response(&mut server, &client.packet(2, 0, 2, &[]));
        assert_eq!(whole.kind, 3);
        assert_eq!(
            whole.images,
            [
                live("fresh", "re-added", ""),
                live("survivor", "existing", "")
            ]
        );

        // Re-removing the re-added key fills GONE; another removal at the other door evicts again.
        assert_eq!(server.other(&remove("fresh")), [1]);
        assert_eq!(
            expect_response(&mut server, &client.packet(3, 0, 2, &[])).kind,
            0
        );
        assert_eq!(server.other(&add("newer", "")), [1]);
        assert_eq!(server.other(&remove("newer")), [1]);
        let below_floor = expect_response(&mut server, &client.packet(4, 0, 2, &[]));
        assert_eq!(below_floor.kind, 3);
        assert_eq!(below_floor.images, [live("survivor", "existing", "")]);
        let at_floor = expect_response(&mut server, &client.packet(5, 0, 2, &[]));
        let mut retained = vec![removed("fresh")];
        retained.extend_from_slice(&previously_removed[..keys.len() - 2]);
        retained.push(removed("newer"));
        assert_eq!(at_floor.kind, 0);
        assert_eq!(at_floor.images, retained);
    }
}

#[test]
fn delayed_and_overlapping_runs_keep_the_first_outcomes() {
    for limits in [Limits::V1, SMALL] {
        let (mut server, mut client) = setup(limits);
        let first = remove("absent");
        client.send(&mut server, 0, 0, std::slice::from_ref(&first));
        let later = [append("note", "duplicate text"), add("note", "first title")];
        let decided = client.send(&mut server, 1, 0, &later);
        assert_eq!(decided.outcomes, [(1, None), (2, Some(2)), (3, None)]);
        let acked = client.send(&mut server, 3, 1, &[]);
        assert_eq!(acked.outcomes, [(2, Some(2)), (3, None)]);

        assert_eq!(server.other(&replace("note", "current title")), [1]);
        assert_eq!(server.other(&append("note", "outside")), [1]);
        let stale_only = client.packet(0, 0, 1, std::slice::from_ref(&first));
        let stale_partial = client.packet(0, 0, 1, &[first, later[0].clone()]);
        let stale_empty = client.packet(0, 0, 1, &[]);
        for packet in [&stale_only, &stale_partial, &stale_empty] {
            let stale = expect_status(&mut server, packet, 4);
            assert_eq!(
                (stale.position, stale.frontier, stale.acknowledged),
                (5, 3, 1)
            );
            assert_eq!(stale.chain, decided.chain);
        }

        let resend = client.packet(0, 0, 2, &later);
        let before = server.clone();
        let response = expect_response(&mut server, &resend);
        assert_eq!(server, before);
        assert_eq!(
            (response.position, response.frontier, response.acknowledged),
            (5, 3, 1)
        );
        assert_eq!(response.outcomes, [(2, Some(2)), (3, None)]);
        assert_eq!(response.images, [live("note", "current title", "outside")]);

        let fresh = append("note", "-new");
        let overlap = client.packet(5, 1, 3, &[later[1].clone(), fresh.clone()]);
        let response = expect_response(&mut server, &overlap);
        assert_eq!(
            (response.position, response.frontier, response.acknowledged),
            (6, 4, 1)
        );
        assert_eq!(response.chain, extend_chain(decided.chain, &fresh));
        assert_eq!(response.outcomes, [(2, Some(2)), (3, None), (4, None)]);
        assert_eq!(
            response.images,
            [live("note", "current title", "outside-new")]
        );
        let before = server.clone();
        assert_eq!(expect_response(&mut server, &overlap), response);
        assert_eq!(server, before);
    }
}

#[test]
fn registration_restart_and_installation_isolation() {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let second = [0xb7; 16];
    let (mut left, mut first_client) = setup(SMALL);
    let mut second_client = Client::new(second);
    let mut right = Server::start(INCARNATION, SMALL, 0);
    let second_poll = second_client.packet(0, 0, 1, &[]);
    expect_refusal(&mut left, &second_poll, 2);
    left.register(second);
    right.register(second);
    right.register(INSTALLATION);
    assert_eq!(left, right);
    assert_eq!(
        expect_response(&mut left, &second_poll).chain,
        second_client.chains[0]
    );

    let start = [add("shared", "title")];
    let packet = first_client.packet(0, 0, 1, &start);
    let first_reply = first_client.send(&mut left, 0, 0, &start);
    assert_eq!(expect_response(&mut right, &packet), first_reply);
    let append_shared = [append("shared", "second writer")];
    let packet = second_client.packet(1, 0, 1, &append_shared);
    let second_reply = second_client.send(&mut left, 1, 0, &append_shared);
    assert_eq!(expect_response(&mut right, &packet), second_reply);
    assert_eq!((first_reply.position, second_reply.position), (1, 2));
    assert_eq!((first_reply.frontier, second_reply.frontier), (1, 1));
    assert_ne!(first_reply.chain, second_reply.chain);
    assert_eq!(
        second_reply.images,
        [live("shared", "title", "second writer")]
    );

    let packet = first_client.packet(1, 1, 2, &[]);
    let ack = first_client.send(&mut left, 1, 1, &[]);
    assert_eq!(expect_response(&mut right, &packet), ack);
    assert_eq!(ack.images, second_reply.images);
    assert!(ack.outcomes.is_empty());
    // Leave live rows, an eviction floor, tombstones, chain anchors and outcomes in state.
    for key in ["one", "two", "three"] {
        let add = add(key, "");
        let remove = remove(key);
        assert_eq!(left.other(&add), [1]);
        assert_eq!(right.other(&add), [1]);
        assert_eq!(left.other(&remove), [1]);
        assert_eq!(right.other(&remove), [1]);
    }
    left.register(INSTALLATION);
    left.register(second);
    left.restart();
    assert_eq!(left, right);
    let mut left_hash = DefaultHasher::new();
    let mut right_hash = DefaultHasher::new();
    left.hash(&mut left_hash);
    right.hash(&mut right_hash);
    assert_eq!(left_hash.finish(), right_hash.finish());

    let poll = second_client.packet(0, 0, 2, &[]);
    let reply = expect_response(&mut left, &poll);
    assert_eq!(reply, expect_response(&mut right, &poll));
    assert_eq!((reply.kind, reply.position, reply.acknowledged), (3, 8, 0));
    assert_eq!(reply.outcomes, [(1, None)]);
    assert_eq!(reply.images, [live("shared", "title", "second writer")]);
    assert_eq!(left, right);
}

#[test]
fn other_writer_checks_the_rule_at_position_exhaustion() {
    let (mut server, client) = setup(SMALL);
    assert_eq!(server.other(&add("live", "title")), [1]);
    // The collection can have this image at exhaustion after other installations' decisions.
    server.state.position = u64::MAX;
    let before = server.clone();
    let cases: &[(_, &[u8])] = &[
        (remove("absent"), &[0]),
        (replace("live", "title"), &[0]),
        (append("live", ""), &[0]),
        (vec![], &[2, 4]),
        (append("absent", ""), &[2, 2]),
        (add("live", ""), &[2, 3]),
        (add("free-slot", ""), &[2, 5]),
        (replace("live", "new"), &[2, 5]),
        (append("live", "new"), &[2, 5]),
        (remove("live"), &[2, 5]),
    ];
    for (op, result) in cases {
        let bytes = server.other(op);
        assert_eq!(bytes, *result);
        assert!(read_other(&bytes).is_some());
        assert_eq!(server, before);
    }
    let poll = client.packet(0, 0, 1, &[]);
    let response = expect_response(&mut server, &poll);
    assert_eq!(response.position, u64::MAX);
    assert_eq!(response.images, [live("live", "title", "")]);
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        for chunk in bytes.chunks_mut(8) {
            chunk.copy_from_slice(&self.next().to_be_bytes()[..chunk.len()]);
        }
        bytes
    }
}

fn submit_arbitrary_operations(
    server: &mut Server,
    client: &mut Client,
    position: &mut u64,
    pending: &mut Vec<Vec<u8>>,
) {
    let count = pending.len() as u64;
    let ack = client.frontier();
    let response = client.send(server, *position, ack, pending);
    *position += count;
    assert_eq!(response.position, *position);
    assert_eq!(response.acknowledged, ack);
    assert_eq!(response.outcomes.len() as u64, count);
    pending.clear();
}

#[test]
fn arbitrary_bytes_at_both_doors_from_valid_histories() {
    for limits in [Limits::V1, SMALL] {
        let (mut server, mut client) = setup(limits);
        client.send(&mut server, 0, 0, &[add("seed", "title"), add("gone", "")]);
        assert_eq!(server.other(&remove("gone")), [1]);
        client.send(
            &mut server,
            3,
            1,
            &[append("seed", "body"), append("missing", "")],
        );
        let mut position = client.send(&mut server, 5, 2, &[]).position;
        let mut rng = Random(0xc995_4c1e_a814_3bb5);
        let mut pending = Vec::new();

        for sample in 0..100_000 {
            let value = rng.next() as usize;
            let length = if sample % 257 == 0 {
                4_100 + value % 500
            } else if sample % 11 == 0 {
                value % 513
            } else {
                value % 129
            };
            let bytes = rng.bytes(length);

            // Untouched arbitrary input at both doors.
            let reply = server.request(&bytes);
            assert!(
                read_reply(&reply, limits).is_some(),
                "sample {sample}: {reply:?}"
            );
            let reply = server.other(&bytes);
            let (status, _) = read_other(&reply).unwrap();
            position += u64::from(status == 1);
            // Also put the exact same bytes behind valid request framing and chains.
            if bytes.len() <= 4_229 {
                pending.push(bytes);
                if pending.len() == usize::from(limits.run) {
                    submit_arbitrary_operations(
                        &mut server,
                        &mut client,
                        &mut position,
                        &mut pending,
                    );
                }
            }
            // Mutate a valid packet too, to reach fields ignorant input rarely reaches.
            if sample % 128 == 0 {
                let frontier = client.frontier();
                let mut packet = client.packet(
                    position,
                    frontier,
                    frontier + 1,
                    &[replace("seed", "probe")],
                );
                let index = value % packet.len();
                packet[index] ^= 1 << (value % 8);
                let reply = server.clone().request(&packet);
                assert!(
                    read_reply(&reply, limits).is_some(),
                    "mutated sample {sample}: {reply:?}"
                );
            }
        }
        if !pending.is_empty() {
            submit_arbitrary_operations(&mut server, &mut client, &mut position, &mut pending);
        }
        assert!(client.frontier() > 99_000);
        let ack = client.frontier();
        assert_eq!(
            client.send(&mut server, position, ack, &[]).position,
            position
        );
    }
}

#[test]
fn limits_at_the_ends_of_their_type() {
    let minimum = Limits {
        run: 1,
        kept: 1,
        rows: 1,
        gone: 1,
    };
    let (mut server, mut client) = setup(minimum);
    let too_many_operations = client.packet(0, 0, 1, &[add("one", ""), add("two", "")]);
    expect_refusal(&mut server, &too_many_operations, 1);
    let reply = client.send(&mut server, 0, 0, &[add("one", "")]);
    assert_eq!(reply.images, [live("one", "", "")]);
    assert_eq!(reply.outcomes, [(1, None)]);
    expect_refusal(&mut server, &client.packet(1, 0, 2, &[remove("one")]), 4);
    let reply = client.send(&mut server, 1, 1, &[remove("one")]);
    assert_eq!(reply.images, [removed("one")]);
    assert_eq!(reply.outcomes, [(2, None)]);
    assert_eq!(server.other(&add("two", "")), [1]);
    assert_eq!(server.other(&remove("two")), [1]);
    assert_eq!(
        expect_response(&mut server, &client.packet(1, 1, 3, &[])).kind,
        3
    );
    assert_eq!(
        expect_response(&mut server, &client.packet(2, 1, 3, &[])).images,
        [removed("two")]
    );

    let max = u16::MAX;
    let maximum = Limits {
        run: max,
        kept: max,
        rows: max,
        gone: max,
    };
    let (mut server, mut client) = setup(maximum);
    let operations = vec![Vec::new(); usize::from(max)];
    let reply = client.send(&mut server, 0, 0, &operations);
    assert_eq!(reply.position, u64::from(max));
    assert_eq!(reply.outcomes.len(), usize::from(max));
    assert_eq!(reply.outcomes.first(), Some(&(1, Some(4))));
    assert_eq!(reply.outcomes.last(), Some(&(u64::from(max), Some(4))));
}
