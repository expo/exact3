//! A page and its byte-stream carrier, owned by one session (LLP 1172.025 A2a, A7).
#![forbid(unsafe_code)]
use exact_session::authored::{Shift, Sources};
use exact_session_host::selection::Candidate as SelectionCandidate;
use exact_session_host::{
    About, Answer, Answered, Diagnostic, Host, InPlaceStyle, JournalDisposition, JournalReceipt,
    Record, Revisions,
};
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
mod build;

pub struct Web {
    build: exact_session_host::BuildRecord,
    launch_key: String,
    opened: bool,
    about: About,
    helper: PathBuf,
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pipe_failed: bool,
    dir: PathBuf,
    design: exact_static_web::Design,
    sources: Sources,
    launched_sources: Sources,
    shifts: Vec<Shift>,
    current_design: String,
    launched_design: String,
    at: Revisions,
    closed: bool,
    offer: Option<Offer>,
    next_offer: u64,
    recovery: Option<Recovery>,
    replaying: bool,
    replacement: Option<PublicationDir>,
    recovered: Option<PublicationDir>,
    holder: exact_session_host::lease::Holder,
    leases: Vec<exact_session_host::lease::Claim>,
}
mod undo;

enum Candidate<'a> {
    Replay,
    Source(exact_session_host::CheckedStyle<'a>),
    Design(exact_session_host::CheckedToken<'a>),
    InverseDesign(&'a exact_session_host::SourceSplice),
}

enum Prepared {
    Source {
        checked: exact_static_web::SourceEdit,
        file: String,
        text: String,
        shift: Shift,
    },
    Design {
        file: String,
        checked: exact_static_web::TokenEdit,
    },
    Reopen {
        next: Box<exact_static_web::Design>,
        file: String,
        text: String,
        publication: PublicationDir,
    },
}

impl Prepared {
    fn file(&self) -> &str {
        match self {
            Self::Source { file, .. } | Self::Design { file, .. } | Self::Reopen { file, .. } => {
                file
            }
        }
    }
}

struct Offer {
    id: u64,
    prepared: Prepared,
    key: String,
    input: Option<exact_session_host::BuildInput>,
    at: Revisions,
    url: String,
    port: Option<exact_session_host::lease::Claim>,
}

struct Recovery {
    url: Option<String>,
    baseline: bool,
    publication: Option<PublicationDir>,
    port: Option<exact_session_host::lease::Claim>,
}

struct PublicationDir(PathBuf);
impl PublicationDir {
    fn name(&self) -> &str {
        self.0
            .file_name()
            .and_then(|name| name.to_str())
            .expect("publication slot")
    }
}
impl Drop for PublicationDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Web {
    pub fn launch_at(app: &Path, dir: &Path) -> Result<Self, String> {
        let parent = dir
            .parent()
            .ok_or("the web copy needs a parent directory")?;
        let id = dir
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("the web copy needs a name")?;
        Self::launch(app, parent, id)
    }
    /// `scratch/session_id` is an exclusive lease containing publication, profile and port.
    /// The browser starts blank; the first Open boots the app, as the engine host does.
    pub fn launch(app: &Path, scratch: &Path, session_id: &str) -> Result<Self, String> {
        let helper = helper_at(
            &std::env::current_exe().map_err(|e| e.to_string())?,
            Path::new(env!("CARGO_MANIFEST_DIR")),
        )?;
        Self::start(app, scratch, session_id, &helper)
    }
    fn start(app: &Path, scratch: &Path, session_id: &str, helper: &Path) -> Result<Self, String> {
        let sources = Sources::read(app)?;
        let source = sources
            .text("app.contract")
            .ok_or("Read the launched source; restore app.contract")?;
        let selected_design = sources.app_design()?;
        let design_path = selected_design.map(|(path, _)| path.to_owned());
        let current_design = selected_design.map_or_else(String::new, |(_, text)| text.to_owned());
        let launched_design = current_design.clone();
        let mut design = exact_static_web::Design::read_session(
            sources.root().to_owned(),
            source.to_owned(),
            design_path,
            current_design.clone(),
            sources.local_imports()?,
        );
        let source_revision =
            exact_session_host::revision_of(current_design.as_bytes(), design.source().as_bytes());
        if session_id.is_empty()
            || !session_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_#".contains(&b))
        {
            return Err("Use a nonempty session id containing letters, digits, - or _".into());
        }
        let dir = scratch.join(session_id);
        let registry = exact_session_host::lease::Registry::machine()?;
        let holder = exact_session_host::lease::Holder::current(
            scratch
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(session_id),
            app,
        )?;
        let directory = registry.claim(
            &format!("web-directory:{}", dir.display()),
            holder.clone(),
            None,
        )?;
        if directory.reclaimed && dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir(&dir).map_err(|e| {
            format!("Session {session_id} lease: {e}; close its holder or use another id")
        })?;
        let publication = dir.join("publication");
        exact_session_host::stage::advance(&dir, "compile")?;
        let built = design.publish(&publication);
        if built.exit_code != 0 {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("Development publication: {:?}", built.findings));
        }
        let build = build::launched(
            format!("{session_id}/publication"),
            build::key(&built.receipt.input["inputs_sha256"])?,
        );
        exact_session_host::stage::advance(&dir, "launch")?;
        let (child, input, output) =
            Self::spawn(helper, &dir, session_id, sources.revision(), "publication").inspect_err(
                |_| {
                    let _ = std::fs::remove_dir_all(&dir);
                },
            )?;
        let about = About {
            design: source_revision,
            host: "web".into(),
            platform: Some("web".into()),
            refuses: vec!["clock".into()],
        };
        let mut host = Self {
            launch_key: build.key.clone(),
            opened: false,
            build,
            about,
            helper: helper.into(),
            child,
            input,
            output,
            pipe_failed: false,
            dir,
            design,
            launched_sources: sources.clone(),
            shifts: Vec::new(),
            sources,
            current_design,
            launched_design,
            at: Revisions::default(),
            closed: false,
            offer: None,
            next_offer: 0,
            recovery: None,
            replaying: false,
            replacement: None,
            recovered: None,
            holder,
            leases: vec![directory],
        };
        let ready = host.read()?;
        let port = host
            .claim_port(ready["port"].as_u64())
            .map_err(|error| format!("Web launch: {ready}; {error}"))?;
        host.leases.push(port);
        Ok(host)
    }

    fn spawn(
        helper: &Path,
        dir: &Path,
        session: &str,
        revision: &str,
        site: &str,
    ) -> Result<(Child, ChildStdin, BufReader<ChildStdout>), String> {
        let mut child = Command::new("bun")
            .arg(helper)
            .arg(dir)
            .arg(session)
            .arg(revision)
            .arg(site)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("Start Bun: {error}; install Bun"))?;
        let input = child.stdin.take().expect("piped input");
        let output = BufReader::new(child.stdout.take().expect("piped output"));
        Ok((child, input, output))
    }

    fn restart_helper(&mut self) -> Result<(), String> {
        let name = self
            .dir
            .file_name()
            .and_then(|name| name.to_str())
            .expect("session name");
        let launch = self
            .replacement
            .as_ref()
            .map_or("publication", PublicationDir::name);
        let (child, input, output) = Self::spawn(
            &self.helper,
            &self.dir,
            name,
            self.launched_sources.revision(),
            launch,
        )?;
        drop(std::mem::replace(&mut self.input, input));
        self.output = output;
        self.pipe_failed = false;
        let mut previous = std::mem::replace(&mut self.child, child);
        previous
            .wait()
            .map_err(|error| format!("Reap the retired web helper: {error}"))?;
        let ready = self.read()?;
        let port = self.claim_port(ready["port"].as_u64())?;
        self.replace_port(port);
        Ok(())
    }

    fn claim_port(&self, port: Option<u64>) -> Result<exact_session_host::lease::Claim, String> {
        let port = port
            .and_then(|port| u16::try_from(port).ok())
            .filter(|&port| port != 0)
            .ok_or(
                "The web helper did not name its port; check the browser and carrier installation",
            )?;
        exact_session_host::lease::Registry::machine()?.claim(
            &format!("port:{port}"),
            self.holder.clone(),
            None,
        )
    }

    fn replace_port(&mut self, port: exact_session_host::lease::Claim) {
        self.leases.pop();
        self.leases.push(port);
    }
    fn read(&mut self) -> Result<serde_json::Value, String> {
        loop {
            let reply: serde_json::Value = exact_session::api::receive(&mut self.output)
                .map_err(|error| format!("Web carrier did not answer: {error}"))
                .and_then(|reply| reply.ok_or_else(|| "Web carrier closed before answering".into()))
                .inspect_err(|_| self.pipe_failed = true)?;
            if reply["recoverEdit"] != true {
                if reply["recoveryPending"] == true && self.recovery.is_none() {
                    self.recovery = Some(Recovery {
                        url: None,
                        baseline: false,
                        publication: None,
                        port: None,
                    });
                }
                return Ok(reply);
            }
            let command = self
                .recover_publication()
                .unwrap_or_else(|error| serde_json::json!({"error":error}));
            exact_session::api::send(&mut self.input, &command)
                .map_err(|error| format!("Send the recovery publication: {error}"))?;
        }
    }

    fn accepted_publication(&self) -> Result<PublicationDir, String> {
        let name = if self
            .recovered
            .as_ref()
            .is_some_and(|dir| dir.0.ends_with("accepted-a"))
        {
            "accepted-b"
        } else {
            "accepted-a"
        };
        let publication = PublicationDir(self.dir.join(name));
        let (_, key) = self.publish_replacement(self.design.accepted_copy(), &publication)?;
        if key != self.build.key {
            return Err(
                "The accepted publication inputs changed; restore them before reloading".into(),
            );
        }
        Ok(publication)
    }

    fn recover_publication(&mut self) -> Result<serde_json::Value, String> {
        let publication = self.accepted_publication()?;
        let command = serde_json::json!({"recover_edit":publication.name()});
        self.recovered = Some(publication);
        Ok(command)
    }

    fn reload_page(&mut self) -> Result<Option<Revisions>, String> {
        let Some(recovery) = &self.recovery else {
            return Ok(None);
        };
        if recovery.publication.is_none() {
            let publication = self.accepted_publication()?;
            self.recovery
                .as_mut()
                .expect("pending recovery")
                .publication = Some(publication);
        }
        let recovery = self.recovery.as_ref().expect("pending recovery");
        let mut details = serde_json::json!({
            "slot": recovery.publication.as_ref().expect("published recovery").name(),
            "baseline": recovery.baseline
        });
        if recovery.baseline {
            details["source_revision"] = serde_json::json!(self.launched_sources.revision());
        }
        if let Some(url) = &recovery.url {
            details["url"] = serde_json::json!(url);
        }
        let command = serde_json::json!({"reload_edit":details});
        let exchange = |host: &mut Self| {
            exact_session::api::send(&mut host.input, &command)
                .map_err(|error| format!("Send the accepted publication: {error}"))
                .inspect_err(|_| host.pipe_failed = true)?;
            host.read()
        };
        let restarted = self.pipe_failed;
        if restarted {
            self.restart_helper()?;
        }
        let reply = match exchange(self) {
            Ok(reply) => reply,
            Err(error) if !restarted => {
                self.restart_helper()
                    .map_err(|restart| format!("{error}; restart the web helper: {restart}"))?;
                exchange(self)?
            }
            Err(error) => return Err(error),
        };
        if let Some(error) = reply["error"].as_str() {
            return Err(error.into());
        }
        let at = serde_json::from_value(reply["editReloaded"].clone()).map_err(|error| {
            format!("The reloaded document did not report its presentation: {error}")
        })?;
        let port = reply["port"]
            .as_u64()
            .ok_or("The reloaded document has no listener port")?;
        let resource = format!("port:{port}");
        if self
            .leases
            .last()
            .is_none_or(|lease| lease.resource() != resource)
        {
            let pending = self.recovery.as_mut().expect("pending recovery");
            let claim = match pending
                .port
                .take()
                .filter(|lease| lease.resource() == resource)
            {
                Some(claim) => claim,
                None => self.claim_port(Some(port))?,
            };
            self.replace_port(claim);
        }
        let recovery = self.recovery.take().expect("pending recovery");
        if recovery.baseline {
            self.replacement = recovery.publication;
            self.recovered = None;
        } else {
            self.recovered = recovery.publication;
        }
        self.at = at;
        Ok(Some(at))
    }

    fn decision(
        &mut self,
        message: serde_json::Value,
        expected: &str,
    ) -> Result<serde_json::Value, String> {
        exact_session::api::send(&mut self.input, &message)
            .map_err(|e| format!("Send web decision: {e}"))?;
        let reply = self.read()?;
        if reply[expected] == true {
            Ok(reply)
        } else {
            Err(format!("Web decision: {reply}"))
        }
    }

    fn discard_replay(&mut self, error: String) -> String {
        match self.decision(serde_json::json!({"finish_replay":false}), "replaySettled") {
            Ok(_) => error,
            Err(dispose) => format!("{error}; discard the candidate: {dispose}"),
        }
    }

    fn spare_publication(&self) -> (&'static str, PublicationDir) {
        let mut name = "reopen-a";
        if self
            .replacement
            .as_ref()
            .is_some_and(|dir| dir.0.ends_with(name))
        {
            name = "reopen-b";
        }
        (name, PublicationDir(self.dir.join(name)))
    }

    fn publish_replacement(
        &self,
        mut design: exact_static_web::Design,
        publication: &PublicationDir,
    ) -> Result<(exact_static_web::Design, String), String> {
        let built = design.publish(&publication.0);
        if built.exit_code != 0 {
            return Err(format!("Publish the replacement: {:?}", built.findings));
        }
        Ok((design, build::key(&built.receipt.input["inputs_sha256"])?))
    }

    fn acknowledge_edit(&mut self, id: u64, accept: bool) -> Result<(), String> {
        if self.pipe_failed {
            return Err("The web helper pipe failed before the edit could be settled".into());
        }
        let message = serde_json::json!({"edit_decision":{"id":id,"accept":accept}});
        exact_session::api::send(&mut self.input, &message)
            .map_err(|error| format!("Send web edit decision: {error}"))
            .inspect_err(|_| self.pipe_failed = true)?;
        let reply = self.read()?;
        if reply["editAcknowledged"] == true
            || (!accept && (reply["editDeferred"] == true || reply["editAbsent"] == true))
        {
            Ok(())
        } else {
            Err(format!("Web edit decision: {reply}"))
        }
    }

    fn refuse_offer(&mut self, id: u64) -> Result<Option<Revisions>, String> {
        self.settle_offer(id, false, None, None, None)
    }

    fn settle_offer(
        &mut self,
        id: u64,
        accept: bool,
        url: Option<String>,
        baseline: Option<PublicationDir>,
        port: Option<exact_session_host::lease::Claim>,
    ) -> Result<Option<Revisions>, String> {
        let Err(decision) = self.acknowledge_edit(id, accept) else {
            if let Some(publication) = baseline {
                self.replacement = Some(publication);
                self.recovered = None;
                self.replace_port(port.expect("a replacement holds its listener lease"));
            }
            return Ok(None);
        };
        if self.replaying {
            return Err(decision);
        }
        self.recovery = Some(Recovery {
            url,
            baseline: baseline.is_some(),
            publication: baseline,
            port,
        });
        self.reload_page()
            .map_err(|reload| format!("{decision}; reload the accepted publication: {reload}"))
    }

    fn exchange(
        &mut self,
        record: &Record,
        mut candidate: Candidate<'_>,
        checked_write: bool,
        disposition: &mut JournalDisposition,
    ) -> Result<Answer, String> {
        let measuring = matches!(record, Record::SetStyle { .. } | Record::SetToken { .. });
        let stage = || {
            measuring
                .then(exact_static_web::edit_timing::start)
                .flatten()
        };
        let mut wire = serde_json::to_value(record).map_err(|e| e.to_string())?;
        if let Record::MountedAt { .. } = record {
            wire["mounted_at"]["live_revision"] = serde_json::json!(self.sources.revision());
        }
        if let Record::PublishedSite(id) = record {
            wire["published_site"] =
                serde_json::json!({"id": id, "source_revision": self.sources.revision()});
        }
        if matches!(record, Record::Selected { .. }) {
            wire["selected"]["source_revision"] = serde_json::json!(self.sources.revision());
        }
        if let Record::SelectNode(candidate) = record {
            let wire = &mut wire["select_node"];
            wire["source_revision"] = serde_json::json!(self.sources.revision());
            if let SelectionCandidate::Site(identity) = candidate {
                let mut here = identity.clone();
                let mut launched = identity.clone();
                let here = self
                    .shifts
                    .iter()
                    .try_for_each(|shift| shift.apply(&mut here))
                    .and_then(|()| self.sources.resolve(&here));
                let launched = self
                    .shifts
                    .iter()
                    .rev()
                    .try_for_each(|shift| shift.revert(&mut launched))
                    .and_then(|()| self.launched_sources.resolve(&launched));
                wire["site"] = serde_json::json!({
                    "keys": identity.keys,
                    "here": here,
                    "launched": launched,
                });
            }
        }
        let offering = checked_write
            && matches!(
                &candidate,
                Candidate::Design(_) | Candidate::InverseDesign(_) | Candidate::Source(_)
            );
        let mut publication = None;
        if let Candidate::InverseDesign(splice) = &candidate {
            let (prepared, key, input, table) = self.prepare_inverse_design(record, splice)?;
            wire["set_token"]["publication"] = table;
            publication = Some((prepared, key, input));
        } else if let Record::SetToken { name, value, range } = record {
            let file = self.design_file()?.to_owned();
            let mut checked = self
                .design
                .prepare_ranged_token_edit(name, value, range.as_ref())?;
            if let Candidate::Design(write) = &mut candidate {
                (write.stage)(&self.current_design, checked.design())?;
            }
            let input = exact_session_host::BuildInput::changed(
                &file,
                &self.current_design,
                checked.design(),
            );
            let (prepared, key, table) = if checked.requires_reopen() {
                self.prepare_replacement(
                    self.design.replacement(&checked)?,
                    file,
                    checked.design(),
                )?
            } else {
                let key = build::key(&checked.table["inputs_sha256"])?;
                let table = std::mem::take(&mut checked.table);
                (Prepared::Design { file, checked }, key, table)
            };
            wire["set_token"]["publication"] = table;
            publication = Some((prepared, key, input));
        }
        if let Candidate::Source(write) = &candidate {
            let path = &write.compiled.path;
            let file = self
                .sources
                .name_at(path)
                .ok_or("The edited file is outside this publication; reopen the page")?;
            let input_file = path
                .strip_prefix(self.design.app())
                .unwrap_or(path)
                .to_string_lossy();
            let input =
                exact_session_host::BuildInput::changed(&input_file, write.before, write.after);
            let mut checked = self
                .design
                .prepare_checked_source_edit(write.after.to_owned(), Some(write.compiled))?;
            let key = build::key(&checked.table["inputs_sha256"])?;
            wire["set_style"]["publication"] = std::mem::take(&mut checked.table);
            if write.selected {
                wire["set_style"]["held_selection"] = true.into();
            }
            let shift = Shift::new(file, write.before, write.after, write.range);
            publication = Some((
                Prepared::Source {
                    checked,
                    file: file.to_owned(),
                    text: write.after.to_owned(),
                    shift,
                },
                key,
                input,
            ));
        }
        let offer_id = if publication.is_some() {
            self.next_offer = self
                .next_offer
                .checked_add(1)
                .filter(|&id| id < 1 << 53)
                .ok_or("This session used every edit offer id. Start a new session.")?;
            Some(self.next_offer)
        } else {
            None
        };
        if let Some(id) = offer_id {
            wire[record.verb().expect("publication edit").replace('-', "_")]["offer"] =
                serde_json::json!(id);
        }
        let transport = stage();
        let mut line = serde_json::to_vec(&wire).map_err(|e| e.to_string())?;
        line.push(b'\n');
        if transport.is_some() {
            exact_static_web::edit_timing::finish(
                transport,
                "serialize edit",
                serde_json::json!({"bytes":line.len()}),
            );
        }
        let claim = match &candidate {
            Candidate::Design(write) => Some(write.claim),
            Candidate::Source(write) => Some(write.claim),
            Candidate::Replay | Candidate::InverseDesign(_) => None,
        };
        if claim.is_some_and(|claim| !claim()) {
            return Ok(exact_session_host::superseded_edit(
                self.at,
                record.verb().expect("edit verb"),
            ));
        }
        let received: Result<Answer, String> = (|| {
            self.input
                .write_all(&line)
                .and_then(|_| self.input.flush())
                .map_err(|error| error.to_string())?;
            let reply = self.read()?;
            let capture = reply.get("typeCapture");
            if let Some(capture) = capture {
                *disposition = match (capture["secure"].as_bool(), capture["accepted"].as_bool()) {
                    (Some(true), Some(true)) => JournalDisposition::SecureType,
                    (Some(true), Some(false)) => JournalDisposition::Omit,
                    (Some(false), Some(_)) => JournalDisposition::Keep,
                    _ => {
                        return Err(
                            "The web helper returned an invalid type capture; reopen the page"
                                .into(),
                        )
                    }
                };
            }
            if reply["staleSelection"] == true {
                return Ok(Answer {
                    at: self.at,
                    result: Err(Box::new(exact_session::edit::no_selection(
                        "The selected presentation changed",
                    ))),
                });
            }
            if let Some(message) = reply["inputRefusal"].as_str() {
                let id = if reply["missingInput"] == true {
                    exact_diag::ids::SESSION_NO_TARGET
                } else {
                    exact_diag::ids::SESSION_REFUSED
                };
                let verb = record
                    .verb()
                    .ok_or("a browser input refusal must name a verb")?;
                return Ok(self.refused_for(id, message.into(), verb));
            }
            if let Some(error) = reply["error"].as_str() {
                return Err(error.into());
            }
            let edit_id = reply["offer"].as_u64();
            let candidate_port = reply["candidate_port"].as_u64();
            let url = reply["offer_url"].as_str().map(str::to_owned);
            if matches!(record, Record::Type { .. }) && capture.is_none() {
                return Err(
                    "The web helper did not report its type capture; reopen the page".into(),
                );
            }
            let answer: Answer =
                serde_json::from_value(reply).map_err(|error| format!("Web answer: {error}"))?;
            if matches!(
                (record, &answer.result),
                (Record::SetStyle { .. }, Ok(Answered::StyleSet(_)))
                    | (Record::SetToken { .. }, Ok(Answered::TokenSet(_)))
            ) {
                let id = offer_id
                    .filter(|id| Some(*id) == edit_id)
                    .ok_or("The document did not return the session's offer id; reopen the page")?;
                let url = url.ok_or("The edit offer did not report its URL; reopen the page")?;
                let (prepared, key, input) = publication
                    .ok_or("accepted edit has no publication receipt; reopen the page")?;
                let port = matches!(prepared, Prepared::Reopen { .. })
                    .then(|| self.claim_port(candidate_port))
                    .transpose()?;
                self.offer = Some(Offer {
                    id,
                    prepared,
                    key,
                    input,
                    at: answer.at,
                    url,
                    port,
                });
            }
            Ok(answer)
        })();
        let mut answer = match (offer_id, received) {
            (Some(id), Err(error)) => {
                let cleanup = self.refuse_offer(id);
                return Err(match cleanup {
                    Ok(_) => error,
                    Err(cleanup) => format!("{error}; refuse the offer: {cleanup}"),
                });
            }
            (Some(id), Ok(answer)) if self.offer.is_none() => {
                self.refuse_offer(id)?;
                answer
            }
            (_, result) => result?,
        };
        if let (
            Record::SelectNode(SelectionCandidate::Target(_)),
            Ok(Answered::SelectionRead(Ok(found))),
        ) = (record, &mut answer.result)
        {
            let sources = if found.source_revision == self.sources.revision() {
                &self.sources
            } else if found.source_revision == self.launched_sources.revision() {
                &self.launched_sources
            } else {
                return Err("the page supplied an unknown source revision; reopen it".into());
            };
            found.identity = sources.identity(
                found.place(),
                found
                    .node
                    .keys
                    .clone()
                    .ok_or("the node has no row keys; reopen the page")?,
                found.node.test_id.as_deref(),
            );
            if found.identity.is_none() {
                return Err("the declaration's source is absent; reopen the app".into());
            }
        }
        if self.offer.is_some() {
            if !offering {
                if let Some(at) = self.decide(true)? {
                    answer.edit_reloaded(at);
                }
            }
        } else if matches!(record, Record::Open(_)) && answer.result.is_ok() {
            if self.opened {
                build::reused(&mut self.build);
            }
            self.opened = true;
        }
        if matches!(answer.result, Ok(Answered::Relaunched)) {
            self.build.previous_key = Some(std::mem::replace(
                &mut self.build.key,
                self.launch_key.clone(),
            ));
            self.build.steps = vec![exact_session_host::BuildStep {
                name: "publication".into(),
                status: exact_session_host::BuildStatus::Reused,
                inputs: vec![],
                reason: None,
                elapsed_ms: Some(0),
            }];
            self.opened = false;
            self.design.reset();
            self.sources = self.launched_sources.clone();
            self.shifts.clear();
            self.current_design = self.launched_design.clone();
            self.refresh_revision();
        }
        Ok(answer)
    }

    fn design_file(&self) -> Result<&str, String> {
        self.design
            .selected_design()
            .and_then(|(path, _)| self.sources.name_at(path))
            .ok_or_else(|| {
                "The selected design is outside this publication; reopen the page".into()
            })
    }

    fn refresh_revision(&mut self) {
        self.about.design = exact_session_host::revision_of(
            self.current_design.as_bytes(),
            self.design.source().as_bytes(),
        );
    }

    fn decide(&mut self, accept: bool) -> Result<Option<Revisions>, String> {
        let Offer {
            id,
            prepared,
            key,
            input,
            at,
            url,
            port,
        } = self
            .offer
            .take()
            .expect("the document reported an edit to settle");
        if !accept {
            return self.refuse_offer(id);
        }
        let mut baseline = None;
        match prepared {
            Prepared::Source {
                checked,
                file,
                text,
                shift,
            } => {
                self.design
                    .accept_source(checked)
                    .expect("the serialized offer holds the current source revision");
                self.sources.accept(&file, &text);
                self.shifts.push(shift);
            }
            Prepared::Design { file, checked } => {
                let text = checked.design().to_owned();
                self.design
                    .accept_token_edit(checked)
                    .expect("the serialized offer holds the current design revision");
                self.sources.accept(&file, &text);
                self.current_design = text;
            }
            Prepared::Reopen {
                next,
                file,
                text,
                publication,
            } => {
                self.design = *next;
                self.launch_key.clone_from(&key);
                self.launched_design.clone_from(&text);
                self.sources.accept(&file, &text);
                self.current_design = text;
                self.launched_sources = self.sources.clone();
                self.shifts.clear();
                baseline = Some(publication);
            }
        }
        build::edited(&mut self.build, key, input, baseline.is_some());
        self.at = at;
        self.refresh_revision();
        self.settle_offer(id, true, Some(url), baseline, port)
    }

    fn refused(&self, id: exact_diag::Id, message: String) -> Answer {
        let verb = match id.name {
            "session.refused" | "session.no-target" => "set-token",
            _ => "reopen",
        };
        self.refused_for(id, message, verb)
    }
    fn refused_for(&self, id: exact_diag::Id, message: String, verb: &str) -> Answer {
        let fix = exact_diag::Fix::command(
            "Read this operation",
            exact_diag::Applicability::None,
            ["exact", "help", verb],
        );
        let d = Diagnostic::new(id, message).fix(fix);
        Answer {
            at: self.at,
            result: Err(Box::new(d)),
        }
    }
}
impl Host for Web {
    fn about(&self) -> &About {
        &self.about
    }
    fn send(&mut self, record: Record) -> Answer {
        self.send_journaled(record).answer
    }

    fn send_journaled(&mut self, record: Record) -> JournalReceipt {
        let typing = matches!(record, Record::Type { .. });
        let mut disposition = JournalDisposition::Keep;
        let answer = self.send_record(record, &mut disposition);
        if typing && answer.result.is_err() && disposition != JournalDisposition::SecureType {
            disposition = JournalDisposition::Omit;
        }
        JournalReceipt {
            answer,
            disposition,
        }
    }
}

impl Web {
    fn send_record(&mut self, record: Record, disposition: &mut JournalDisposition) -> Answer {
        if self.closed {
            return self.refused(
                exact_diag::ids::CLI_INTERNAL,
                "The web host is closed; launch a new host".into(),
            );
        }
        if record != Record::Close {
            if let Err(error) = self.ready() {
                return self.refused(exact_diag::ids::SESSION_REFUSED, error);
            }
        }
        if record == Record::Build {
            return Answer {
                at: self.at,
                result: Ok(Answered::Build(self.build.clone())),
            };
        }
        if let Some(verb) = record
            .verb()
            .filter(|v| self.about.refuses.iter().any(|r| r == v))
        {
            return Answer {
                at: self.at,
                result: Err(Box::new(self.about.refusal(verb))),
            };
        }
        if matches!(record, Record::SetStyle { .. }) {
            return self.offer_style(record, None);
        }
        self.answer_record(record, Candidate::Replay, false, disposition)
    }
}
impl exact_session_host::InPlaceStyle for Web {
    fn edit_holder(&self) -> &exact_session_host::lease::Holder {
        &self.holder
    }

    fn send_style(
        &mut self,
        record: Record,
        source: exact_session_host::CheckedStyle<'_>,
    ) -> Answer {
        if let Err(error) = self.design.check_imports() {
            return self.refused_for(exact_diag::ids::SESSION_REFUSED, error, "set-style");
        }
        if Some(source.before) != self.design.source_at(&source.compiled.path) {
            return self.refused_for(
                exact_diag::ids::SESSION_REFUSED,
                "The app source changed since the page was published; reopen it before editing"
                    .into(),
                "set-style",
            );
        }
        self.answer_edit(record, Candidate::Source(source), true)
    }

    fn send_token(
        &mut self,
        record: Record,
        checked: exact_session_host::CheckedToken<'_>,
    ) -> Answer {
        if let Err(error) = self.design.check_imports() {
            return self.refused_for(exact_diag::ids::SESSION_REFUSED, error, "set-token");
        }
        self.answer_edit(record, Candidate::Design(checked), true)
    }

    fn send_inverse(
        &mut self,
        record: Record,
        splice: &exact_session_host::SourceSplice,
    ) -> Answer {
        self.inverse(record, splice)
    }

    fn ready(&mut self) -> Result<(), String> {
        self.reload_page().map(drop)
    }

    fn decide_edit(&mut self, accept: bool) -> Result<Option<Revisions>, String> {
        self.decide(accept)
    }

    fn position(&mut self, selection: bool) -> Result<exact_session_host::Reopened, String> {
        self.ready()?;
        let position = if selection {
            serde_json::json!("selection")
        } else {
            serde_json::json!(true)
        };
        exact_session::api::send(&mut self.input, &serde_json::json!({"position":position}))
            .map_err(|error| format!("Request the web position: {error}"))?;
        let reply = self.read()?;
        if let Some(error) = reply["error"].as_str() {
            return Err(error.to_owned());
        }
        let frame: exact_session_host::Reopened = serde_json::from_value(reply)
            .map_err(|error| format!("Read the web position: {error}"))?;
        if let Some(offer) = &mut self.offer {
            if frame.at != offer.at {
                return Err(
                    "The offered presentation changed. Wait for it to present before editing"
                        .into(),
                );
            }
            let selected = self.design.selected_design().map(|(path, _)| path);
            if exact_session::authored::design_path(self.design.app()).as_deref() != selected {
                return Err("The selected design changed; reopen the page before editing".into());
            }
            self.sources
                .check_files_except(Some(offer.prepared.file()))?;
            offer.url.clone_from(&frame.url);
        } else {
            self.at = frame.at;
        }
        Ok(frame)
    }

    fn replay_style_at(
        &mut self,
        record: Record,
        place: &exact_session_host::selection::Place,
    ) -> Answer {
        assert!(self.replaying);
        self.offer_style(record, Some(place))
    }

    fn replay_checkpoint(
        &mut self,
        replay: &mut exact_session_host::ReplayHost<'_>,
    ) -> Result<(), String> {
        self.ready()?;
        self.sources.check_files_except(None)?;
        let (name, publication) = self.spare_publication();
        let (design, key) = self.publish_replacement(self.design.launch_copy(), &publication)?;
        if key != self.launch_key {
            return Err("The inputs for the launch publication changed; open a new session".into());
        }
        let ready = self.decision(
            serde_json::json!({"begin_replay":name,"source_revision":self.launched_sources.revision()}),
            "replayReady",
        );
        let port = match ready.and_then(|ready| self.claim_port(ready["candidate_port"].as_u64())) {
            Ok(port) => port,
            Err(error) => return Err(self.discard_replay(error)),
        };
        let opened_build = build::launched(self.build.target.clone(), key);
        let previous = (
            std::mem::replace(&mut self.design, design),
            std::mem::replace(&mut self.current_design, self.launched_design.clone()),
            std::mem::replace(&mut self.build, opened_build),
            std::mem::take(&mut self.opened),
            std::mem::take(&mut self.at),
            self.about.design.clone(),
            std::mem::replace(&mut self.sources, self.launched_sources.clone()),
            std::mem::take(&mut self.shifts),
        );
        self.refresh_revision();
        self.replaying = true;
        let result = replay(self).and_then(|()| {
            if self.build.key == previous.2.key {
                Ok(())
            } else {
                Err("The replay's accepted publication inputs changed; open a new session".into())
            }
        });
        self.replaying = false;
        let handoff = result.and_then(|()| {
            self.decision(serde_json::json!({"finish_replay":true}), "replaySettled")
                .map(drop)
        });
        match handoff {
            Ok(()) => {
                self.replacement = Some(publication);
                self.replace_port(port);
                Ok(())
            }
            Err(error) => {
                (
                    self.design,
                    self.current_design,
                    self.build,
                    self.opened,
                    self.at,
                    self.about.design,
                    self.sources,
                    self.shifts,
                ) = previous;
                Err(self.discard_replay(error))
            }
        }
    }
}
impl Web {
    fn offer_style(
        &mut self,
        record: Record,
        place: Option<&exact_session_host::selection::Place>,
    ) -> Answer {
        let Record::SetStyle {
            test_id,
            property,
            value,
        } = &record
        else {
            unreachable!("only a style record names a style edit")
        };
        let beginning = exact_static_web::edit_timing::start();
        let overlays = self.design.source_overlays();
        let design = self.design.selected_design();
        let edit = match place {
            Some(place) => exact_session::edit::locate_at_with_design(
                self.design.app(),
                place,
                test_id,
                property,
                value,
                &overlays,
                design,
            ),
            None => exact_session::edit::locate_in_with_design(
                self.design.app(),
                test_id,
                property,
                value,
                &overlays,
                design,
            ),
        };
        let edit = match edit {
            Ok(edit) => edit,
            Err(r @ exact_session::edit::Refusal::TargetAt(..)) => {
                return Answer {
                    at: self.at,
                    result: Err(Box::new(r.diagnostic())),
                };
            }
            Err(r) => {
                let id = if matches!(r, exact_session::edit::Refusal::Target(_)) {
                    exact_diag::ids::SESSION_NO_TARGET
                } else {
                    exact_diag::ids::SESSION_REFUSED
                };
                return self.refused(id, r.message().into());
            }
        };
        if beginning.is_some() {
            exact_static_web::edit_timing::finish(
                beginning,
                "locate source literal",
                serde_json::json!({"source_bytes":edit.after.len()}),
            );
        }
        let compiled =
            exact_session::edit::mapped_with_design(&edit, self.design.selected_design());
        let compiled = match compiled {
            Ok(compiled) => compiled,
            Err(error) => {
                let refusal = exact_session::edit::compile_refusal(error, self.design.app(), None);
                return self.refused_for(
                    exact_diag::ids::SESSION_REFUSED,
                    refusal.message().into(),
                    "set-style",
                );
            }
        };
        self.answer_edit(
            record,
            Candidate::Source(exact_session_host::CheckedStyle {
                before: &edit.before,
                after: &edit.after,
                compiled: &compiled,
                range: Shift::range(&edit.before, edit.at),
                selected: false,
                claim: &|| true,
            }),
            false,
        )
    }

    fn answer_edit(
        &mut self,
        record: Record,
        candidate: Candidate<'_>,
        checked_write: bool,
    ) -> Answer {
        self.answer_record(
            record,
            candidate,
            checked_write,
            &mut JournalDisposition::Keep,
        )
    }

    fn answer_record(
        &mut self,
        record: Record,
        candidate: Candidate<'_>,
        checked_write: bool,
        disposition: &mut JournalDisposition,
    ) -> Answer {
        match self.exchange(&record, candidate, checked_write, disposition) {
            Ok(answer) => {
                if matches!(answer.result, Ok(Answered::Closed)) {
                    if record != Record::Close {
                        let verb = record.verb().unwrap_or("open");
                        return self.refused_for(
                            exact_diag::ids::SESSION_REFUSED,
                            format!("The web helper answered `{verb}` with Closed"),
                            verb,
                        );
                    }
                    self.closed = true;
                    if let Err(e) = self.child.wait() {
                        return self.refused(
                            exact_diag::ids::CLI_INTERNAL,
                            format!("Reap web helper: {e}"),
                        );
                    }
                    if let Err(e) = std::fs::remove_dir_all(&self.dir) {
                        return self.refused(
                            exact_diag::ids::CLI_INTERNAL,
                            format!("Release session lease: {e}"),
                        );
                    }
                    self.leases.clear();
                }
                if self.offer.is_none() && !matches!(record, Record::SelectNode(_)) {
                    self.at = answer.at;
                }
                answer
            }
            Err(error)
                if matches!(
                    record,
                    Record::PublishedSite(_) | Record::Selected { .. } | Record::MountedAt { .. }
                ) =>
            {
                self.refused_for(
                    exact_diag::ids::SESSION_REFUSED,
                    error,
                    record.verb().expect("selected reader verb"),
                )
            }
            Err(error) => self.refused(
                if matches!(
                    record,
                    Record::SetToken { .. } | Record::SetStyle { .. } | Record::Scroll { .. }
                ) {
                    exact_diag::ids::SESSION_REFUSED
                } else {
                    exact_diag::ids::CLI_INTERNAL
                },
                error,
            ),
        }
    }
}
impl Drop for Web {
    fn drop(&mut self) {
        if !self.closed {
            if self
                .exchange(
                    &Record::Close,
                    Candidate::Replay,
                    false,
                    &mut JournalDisposition::Keep,
                )
                .is_err()
            {
                let _ = self.child.kill();
            }
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/carrier.rs"]
mod tests;

fn helper_at(executable: &Path, checkout: &Path) -> Result<PathBuf, String> {
    let root = executable
        .parent()
        .and_then(Path::parent)
        .ok_or("the executable needs a toolchain directory")?;
    let manifest = root.join("manifest.json");
    let helper = match std::fs::read(&manifest) {
        Ok(bytes) => {
            let core: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|e| format!("Read toolchain manifest: {e}; refetch the pin"))?;
            let hash = core["parts"]["browser"]["sha256"]
                .as_str()
                .filter(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
                .ok_or("the core manifest has no browser part pin; refetch the toolchain")?;
            root.parent()
                .ok_or("the toolchain needs a cache directory")?
                .join(hash)
                .join("session/web/helper.mjs")
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => checkout.join("helper.mjs"),
        Err(e) => {
            return Err(format!(
                "Read toolchain manifest: {e}; repair the installation"
            ));
        }
    };
    if !helper.is_file() {
        return Err("the browser helper is missing; run the pinned bootstrap with open web to fetch its browser part".into());
    }
    Ok(helper)
}
#[cfg(test)]
mod lookup_tests;
