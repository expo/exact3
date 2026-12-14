//! The session's end of the pipe: a carrier process, each answer heard on a thread of its
//! own, and its end heard once.
use crate::{Answered, Asked, MARK};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc};

mod input;

/// What the session hears from a carrier.
#[derive(Debug, PartialEq)]
pub enum Heard {
    Answered(Answered),
    /// The writer stopped. Drain the reader through Ended before failing pending calls.
    WriteFailed(String),
    /// Its output closed, or carried a marked line that is not an answer: it answers no
    /// more, and what it was asked is unanswered.
    Ended(String),
}

/// A running carrier. Dropping it ends the process.
pub struct Carrier {
    child: Child,
    input: Arc<input::Input>,
    ask: Option<mpsc::Sender<Asked>>,
}

impl Carrier {
    /// Start `command` and hear each answer, then its end, through `heard`.
    pub fn start(
        mut command: Command,
        heard: impl Fn(Heard) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let (input, stdin) = input::pair().map_err(|e| e.to_string())?;
        command.stdin(stdin).stdout(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| format!("the carrier did not start: {e}"))?;
        let output = child.stdout.take().expect("piped output");
        let (ask, requests) = mpsc::channel::<Asked>();
        let heard = Arc::new(heard);
        let writing = heard.clone();
        let input = Arc::new(input);
        let writer = input.clone();
        std::thread::spawn(move || {
            for request in requests {
                let mut line = serde_json::to_vec(&request).expect("a call encodes");
                line.push(b'\n');
                if let Err(error) = (&*writer).write_all(&line) {
                    writing(Heard::WriteFailed(format!(
                        "the carrier does not read: {error}"
                    )));
                    return;
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                let Some(json) = line.strip_prefix(MARK) else {
                    continue;
                };
                match serde_json::from_str(json) {
                    Ok(answered) => heard(Heard::Answered(answered)),
                    Err(e) => {
                        return heard(Heard::Ended(format!(
                            "it wrote an answer that does not decode: {e}"
                        )))
                    }
                }
            }
            heard(Heard::Ended("its output closed".into()));
        });
        Ok(Self {
            child,
            input,
            ask: Some(ask),
        })
    }

    /// Queue a call on this carrier's writer without waiting for standard input.
    pub fn ask(&mut self, asked: &Asked) -> Result<(), String> {
        self.ask
            .as_ref()
            .ok_or("the carrier's writer has stopped")?
            .send(asked.clone())
            .map_err(|_| "the carrier's writer has stopped".into())
    }

    /// Stop the process while leaving the reader to report answers already written.
    pub fn interrupt(&mut self) {
        if self.ask.take().is_some() {
            input::stop(&self.input);
        }
        let _ = self.child.kill();
    }

    /// End the process and say how it ended.
    pub fn end(mut self) -> String {
        self.interrupt();
        match self.child.wait() {
            Ok(status) => status.to_string(),
            Err(e) => e.to_string(),
        }
    }
}

impl Drop for Carrier {
    fn drop(&mut self) {
        self.interrupt();
        let _ = self.child.wait();
    }
}
