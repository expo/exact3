use exact_session::CoreSessionHost as Interim;
use exact_session_host::{Answered, Completion, Host, Record, Through, Verdict, Work};
use std::{fs, path::Path};

use super::witnesses;

const API: &str = "http://127.0.0.1:43189/api";

pub fn check(
    host: &mut impl Host,
    source: &Path,
    reference: &Path,
    witness_dir: &Path,
) -> Result<(), String> {
    let mut reference = Interim::launch(source, reference)?;
    let mut pair = Pair {
        host,
        reference: &mut reference,
        witness_dir,
        source,
    };
    let result = pair.walk();
    pair.reference
        .send(Record::Close)
        .result
        .map_err(|e| e.message.clone())?;
    result
}

struct Pair<'a, H> {
    host: &'a mut H,
    reference: &'a mut Interim,
    witness_dir: &'a Path,
    source: &'a Path,
}

fn send(host: &mut impl Host, record: Record) -> Result<Answered, String> {
    let verb = format!("{record:?}");
    let answer = host.send(record);
    if answer.at.presented > answer.at.applied {
        return Err(format!(
            "{verb}: presented ahead of applied: {:?}",
            answer.at
        ));
    }
    answer.result.map_err(|e| format!("{verb}: {}", e.message))
}

impl<H: Host> Pair<'_, H> {
    fn walk(&mut self) -> Result<(), String> {
        self.open("/")?;
        self.reply("/items", "items", 200)?;
        self.text("item-1", &["Pencils"])?;
        self.text("item-2", &["Folders"])?;
        self.press("item-1")?;
        self.url("/items/1")?;
        self.reply("/items/1", "item", 200)?;
        self.press("settings-tab")?;
        self.url("/settings")?;
        self.press("preference")?;
        self.press("items-tab")?;
        self.url("/items/1")?;
        self.press("cancel")?;
        self.url("/")?;
        self.text("item-1", &["Pencils", "Quantity: 3"])?;

        self.open("/items/2")?;
        self.reply("/items/2", "item-2", 200)?;
        self.press("cancel")?;
        self.url("/")?;
        self.open("/settings")?;
        self.text("preference", &["Show item counts"])?;
        Ok(())
    }

    fn open(&mut self, path: &str) -> Result<(), String> {
        let check = |answer| match answer {
            Answered::Opened(Ok(url)) if url == path => Ok(()),
            other => Err(format!("open {path}: {other:?}")),
        };
        check(send(self.host, Record::Open(path.into()))?)?;
        check(send(self.reference, Record::Open(path.into()))?)
    }

    fn url(&mut self, expected: &str) -> Result<(), String> {
        let check = |answer| match answer {
            Answered::Url(url) if url == expected => Ok(()),
            other => Err(format!("expected URL {expected}: {other:?}")),
        };
        check(send(self.host, Record::Url)?)?;
        check(send(self.reference, Record::Url)?)
    }

    fn text(&mut self, id: &str, expected: &[&str]) -> Result<(), String> {
        let check = |answer, expected: &[&str]| match answer {
            Answered::Texts(text) if text == expected => Ok(()),
            other => Err(format!("{id} expected {expected:?}: {other:?}")),
        };
        // UIKit exposes the button's accessible name as one label.
        let name = expected.join(" ");
        check(send(self.host, Record::Texts(id.into()))?, &[&name])?;
        check(send(self.reference, Record::Texts(id.into()))?, expected)
    }

    fn press(&mut self, id: &str) -> Result<(), String> {
        let before = witnesses::total(self.witness_dir);
        let record = Record::Press(id.into());
        let native = send(self.host, record.clone())?;
        let reference = send(self.reference, record)?;
        let after = witnesses::total(self.witness_dir);
        match (native, reference) {
            (
                Answered::Input {
                    verdict: Verdict::Accepted,
                    through: Through::Platform,
                },
                Answered::Input {
                    verdict: Verdict::Accepted,
                    ..
                },
            ) if after == before + 1 => Ok(()),
            (native, reference) => Err(format!(
                "{id}: iOS {native:?}, reference {reference:?}, witnesses {before} → {after}"
            )),
        }
    }

    fn reply(&mut self, path: &str, fixture: &str, status: u16) -> Result<(), String> {
        let url = format!("{API}{path}");
        let body = fs::read(self.source.join(format!("data/{fixture}.json")))
            .map_err(|e| e.to_string())?;
        let native = request(self.host, &url)?;
        let reference = request(self.reference, &url)?;
        let signature = |work: Work<_>| {
            (
                work.target,
                work.method,
                work.url,
                work.headers,
                work.body,
                work.forced,
            )
        };
        if signature(native.clone()) != signature(reference.clone()) {
            return Err(format!("{url}: iOS {native:?}, reference {reference:?}"));
        }
        let reply = Completion::Response {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body,
        };
        let check = |answer| match answer {
            Answered::Replied(Verdict::Accepted) => Ok(()),
            other => Err(format!("reply for {url}: {other:?}")),
        };
        check(send(
            self.host,
            Record::Reply {
                capability: native.capability,
                reply: reply.clone(),
            },
        )?)?;
        check(send(
            self.reference,
            Record::Reply {
                capability: reference.capability,
                reply,
            },
        )?)
    }
}

fn request(
    host: &mut impl Host,
    url: &str,
) -> Result<Work<exact_session_host::CapabilityInfo>, String> {
    let Answered::Requests(work) = send(host, Record::Requests)? else {
        return Err("Requests did not answer with work".into());
    };
    work.into_iter()
        .find(|work| work.url == url && work.method == "GET")
        .ok_or_else(|| format!("{} did not request GET {url}", host.about().host))
}
