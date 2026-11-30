use exact_store_api::{Epoch, Refusal, StoreDirectory};
use exact_store_conformance::next::two_call_next;
use std::{
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::{mpsc, Barrier},
};

const ROUNDS: usize = 1_000;
const PARTITION: &str = "EXACT_OPEN_NEXT_CHILD_PARTITION";
const REPLY: &str = "open-next ";
type Answer = Result<Epoch, Refusal>;

fn take(dir: &impl StoreDirectory, path: &Path) -> Answer {
    let (handle, epoch) = dir.open_next(path)?;
    dir.close(handle)?;
    Ok(epoch)
}

fn check_round(expected: Epoch, pair: [Epoch; 2]) -> Result<(), [Epoch; 2]> {
    let mut ordered = pair;
    ordered.sort_unstable();
    (ordered == [expected + 1, expected + 2])
        .then_some(())
        .ok_or(pair)
}

trait Peer {
    fn start(&mut self);
    fn answer(&mut self) -> Answer;
}

fn rounds(directory: &impl StoreDirectory, path: &Path, peer: &mut impl Peer, label: &str) {
    let (mut recorded, mut busy) = (0, 0);
    for _ in 0..ROUNDS {
        peer.start();
        let first = take(directory, path);
        let second = peer.answer();
        let pair = match (first, second) {
            (Ok(first), Ok(second)) => [first, second],
            (Err(Refusal::Busy), Ok(second)) => {
                busy += 1;
                [take(directory, path).unwrap(), second]
            }
            (Ok(first), Err(Refusal::Busy)) => {
                busy += 1;
                peer.start();
                [first, peer.answer().unwrap()]
            }
            pair => panic!("{label}, epoch {recorded}: {pair:?}"),
        };
        check_round(recorded, pair).unwrap();
        assert_eq!(
            directory.open(path, 0).err(),
            Some(Refusal::Superseded {
                requested: 0,
                recorded: recorded + 2,
            })
        );
        recorded += 2;
    }
    println!("{label}: {ROUNDS} simultaneous rounds, {recorded} distinct claims, {busy} Busy");

    // The old launcher releases its lease here. Let the other taker claim and close
    // before the old launcher reopens at the same epoch.
    for _ in 0..ROUNDS {
        let mut other = None;
        let (handle, split) = two_call_next(directory, path, |observed| {
            assert_eq!(observed, recorded + 1);
            peer.start();
            other = Some(peer.answer().unwrap());
        })
        .unwrap();
        directory.close(handle).unwrap();
        let other = other.unwrap();
        assert_eq!(check_round(recorded, [split, other]), Err([split, split]));
        assert_eq!(split, recorded + 1);
        recorded = split;
    }
    println!("{label}: {ROUNDS}/{ROUNDS} seeded rounds claimed the same epoch twice");
}

struct ThreadPeer<'a> {
    barrier: &'a Barrier,
    start: mpsc::Sender<()>,
    answer: mpsc::Receiver<Answer>,
}

impl Peer for ThreadPeer<'_> {
    fn start(&mut self) {
        self.start.send(()).unwrap();
        self.barrier.wait();
    }

    fn answer(&mut self) -> Answer {
        self.answer.recv().unwrap()
    }
}

pub fn threads<D: StoreDirectory>(path: &Path, make: fn() -> D) {
    let barrier = Barrier::new(2);
    std::thread::scope(|scope| {
        let (start, run) = mpsc::channel();
        let (reply, answer) = mpsc::channel();
        let shared = &barrier;
        scope.spawn(move || {
            let directory = make();
            for () in run {
                shared.wait();
                if reply.send(take(&directory, path)).is_err() {
                    break;
                }
            }
        });
        rounds(
            &make(),
            path,
            &mut ThreadPeer {
                barrier: &barrier,
                start,
                answer,
            },
            "threads",
        );
    });
}

struct ProcessPeer {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl ProcessPeer {
    fn line(&mut self) -> String {
        loop {
            let mut line = String::new();
            assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "child exited");
            if let Some((_, reply)) = line.split_once(REPLY) {
                return reply.trim_end().to_owned();
            }
        }
    }
}

impl Peer for ProcessPeer {
    fn start(&mut self) {
        writeln!(self.input, "take").unwrap();
        self.input.flush().unwrap();
    }

    fn answer(&mut self) -> Answer {
        let line = self.line();
        match line.as_str() {
            "busy" => Err(Refusal::Busy),
            epoch => Ok(epoch.parse().unwrap_or_else(|_| panic!("child: {line}"))),
        }
    }
}

pub fn child(directory: impl StoreDirectory) {
    let Some(path) = std::env::var_os(PARTITION) else {
        return;
    };
    let path = Path::new(&path);
    println!("{REPLY}ready");
    for line in io::stdin().lock().lines() {
        assert_eq!(line.unwrap(), "take");
        match take(&directory, path) {
            Ok(epoch) => println!("{REPLY}{epoch}"),
            Err(Refusal::Busy) => println!("{REPLY}busy"),
            Err(error) => panic!("{error:?}"),
        }
    }
}

pub fn processes(path: &Path, directory: impl StoreDirectory, child_test: &str) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", child_test, "--nocapture", "--test-threads=1"])
        .env(PARTITION, path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut peer = ProcessPeer {
        input: child.stdin.take().unwrap(),
        output: BufReader::new(child.stdout.take().unwrap()),
    };
    assert_eq!(peer.line(), "ready");
    rounds(&directory, path, &mut peer, "processes");
    drop(peer.input);
    io::copy(&mut peer.output, &mut io::sink()).unwrap();
    assert!(child.wait().unwrap().success());
}
