use super::{temp, Kind, KINDS};
use exact_store_api::{Refusal, StoreDirectory};
use exact_store_file_host::{Directory, NativeDirectory};
use exact_store_sqlite::SqliteDirectory;
use std::{
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

const WORKER: &str = "EXACT_STORE_KIND_RACE_WORKER";

struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Worker {
    fn start(kind: Kind) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store_kind::race::hourly_store_kind_race",
                "--ignored",
                "--nocapture",
            ])
            .env(WORKER, format!("{kind:?}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.input, "{line}").unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&mut self) -> String {
        loop {
            let mut line = String::new();
            assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
            if let Some(message) = line.trim_end().strip_prefix("race ") {
                return message.to_owned();
            }
        }
    }

    fn finish(mut self) {
        self.send("quit");
        assert!(self.child.wait().unwrap().success());
    }
}

fn contender(directory: impl StoreDirectory) {
    let mut lines = io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let line = line.unwrap();
        if line == "quit" {
            return;
        }
        let path = Path::new(&line);
        println!("race ready");
        assert_eq!(lines.next().unwrap().unwrap(), "go");
        let opened = directory.open_next(path);
        match &opened {
            Ok((_, 1)) => println!("race admitted"),
            Ok((_, epoch)) => panic!("a fresh kind claimed epoch {epoch}"),
            Err(Refusal::DifferentStoreKind { .. }) => println!("race different kind"),
            Err(Refusal::Busy) => println!("race busy"),
            Err(error) => println!("race {error:?}"),
        }
        assert_eq!(lines.next().unwrap().unwrap(), "release");
        if let Ok((handle, _)) = opened {
            directory.close(handle).unwrap();
        }
        println!("race closed");
    }
}

#[test]
#[ignore = "runs 1,000 two-process races for each pair of store kinds"]
fn hourly_store_kind_race() {
    if let Ok(kind) = std::env::var(WORKER) {
        match kind.as_str() {
            "Numbered" => contender(Directory::default()),
            "Native" => contender(NativeDirectory::new(7, Default::default())),
            "Database" => contender(SqliteDirectory),
            _ => panic!("unknown worker kind"),
        }
        return;
    }

    for (i, first) in KINDS.into_iter().enumerate() {
        for second in KINDS.into_iter().skip(i + 1) {
            let mut workers = [Worker::start(first), Worker::start(second)];
            let mut both = 0;
            let mut neither = 0;
            let mut answers = std::collections::BTreeMap::new();
            for round in 0..1000 {
                let root = temp();
                let path = root.path().join("partition");
                for worker in &mut workers {
                    worker.send(path.to_str().unwrap());
                    assert_eq!(worker.receive(), "ready");
                }
                for i in [round % 2, 1 - round % 2] {
                    workers[i].send("go");
                }
                let pair = workers.each_mut().map(Worker::receive);
                for worker in &mut workers {
                    worker.send("release");
                }
                for worker in &mut workers {
                    assert_eq!(worker.receive(), "closed");
                }
                both += usize::from(pair.iter().all(|answer| answer == "admitted"));
                neither += usize::from(pair.iter().all(|answer| answer != "admitted"));
                *answers.entry(pair).or_insert(0) += 1;
            }
            for worker in workers {
                worker.finish();
            }
            println!(
                "{first:?} / {second:?}: both {both}/1000, neither {neither}/1000, {answers:?}"
            );
        }
    }
}
