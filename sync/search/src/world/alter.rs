use super::{wire, Menu, Reply};
use crate::wire::Response;

pub(super) fn alter(menu: &Menu, bytes: &[u8], how: u8) -> Option<Vec<u8>> {
    let l = menu.setup.limits;
    let Reply::Response(mut r) = wire::decode_reply(bytes, l.rows, l.kept) else {
        return None;
    };
    Some(match how {
        0 => {
            r.frontier += 1;
            wire::encode_response(&r)
        }
        1 => {
            r.position += 1;
            wire::encode_response(&r)
        }
        2 => {
            r.acknowledged += 1;
            wire::encode_response(&r)
        }
        3 => {
            r.kind = if r.kind == wire::WHOLE {
                wire::CHANGES
            } else if r.kind == wire::CHANGES {
                wire::WHOLE
            } else {
                return None;
            };
            wire::encode_response(&r)
        }
        4 => {
            r.outcomes.pop()?;
            wire::encode_response(&r)
        }
        5 => {
            r.images
                .push((b"z".to_vec(), Some(wire::encode_row(b"f", b""))));
            wire::encode_response(&r)
        }
        6 => {
            if r.images.is_empty() {
                return None;
            }
            r.kind = wire::GAP;
            wire::encode_response(&r)
        }
        7 => {
            r.installation = menu.setup.observer;
            wire::encode_response(&r)
        }
        8 => {
            r.incarnation += 1;
            wire::encode_response(&r)
        }
        9 => bytes[..bytes.len() - 1].to_vec(),
        10 => vec![3, 2],
        11 => {
            r.chain[0] ^= 1;
            wire::encode_response(&r)
        }
        12 => {
            let (_, v) = r.outcomes.first_mut()?;
            *v = if *v == wire::Verdict::Accepted {
                wire::Verdict::Refused(2)
            } else {
                wire::Verdict::Accepted
            };
            wire::encode_response(&r)
        }
        13 => {
            r.kind = wire::MISMATCH;
            wire::encode_response(&r)
        }
        14 => {
            r.frontier = r.frontier.checked_sub(1)?;
            wire::encode_response(&r)
        }
        15 => {
            if r.images.len() < 2 {
                return None;
            }
            r.images.swap(0, 1);
            wire::encode_response(&r)
        }
        16 => {
            let last = r.images.last()?.clone();
            r.images.push(last);
            wire::encode_response(&r)
        }
        17 => {
            if r.outcomes.len() < 2 {
                return None;
            }
            r.outcomes.swap(0, 1);
            wire::encode_response(&r)
        }
        18 => {
            let last = *r.outcomes.last()?;
            r.outcomes.push(last);
            wire::encode_response(&r)
        }
        19 | 20 => {
            let (_, verdict) = r.outcomes.first_mut()?;
            if how == 19 {
                // Verdict 3 has no reason. Canonicalize the bytes following it.
                *verdict = wire::Verdict::Accepted;
            }
            // The first outcome's verdict byte: after the fields before the outcomes
            // (their count included) and its 8-byte number.
            let at = wire::encode_response(&Response {
                outcomes: vec![],
                ..r.clone()
            })
            .len()
                + 8;
            let mut b = wire::encode_response(&r);
            b[at] = if how == 19 { 3 } else { 0 };
            b
        }
        21 => {
            let mut b = bytes.to_vec();
            b[1] = 5;
            b
        }
        22 => {
            // The first image's presence byte: 92 bytes of fields and the image
            // count, then the key's length and bytes.
            let at = 92 + 2 + r.images.first()?.0.len();
            let mut b = wire::encode_response(&r);
            b[at] = 2;
            b
        }
        23 => {
            if r.kind == wire::GAP && r.images.is_empty() && r.outcomes.is_empty() {
                return None;
            }
            r.kind = wire::GAP;
            r.images.clear();
            r.outcomes.clear();
            wire::encode_response(&r)
        }
        24 => vec![3, 3],
        25 => {
            r.installation = menu.setup.observer;
            r.incarnation += 1;
            wire::encode_response(&r)
        }
        26 => {
            r.incarnation += 1;
            r.kind = wire::MISMATCH;
            wire::encode_response(&r)
        }
        _ => return None,
    })
}
