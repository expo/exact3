//! Session-scoped Rust door/host runtime for `@exact/notifications` (`local` Beta slice,
//! LLP 1209.003 D1/D2, LLP 1172.008 E2/E3/E7/E9/E12).
//!
//! Keeps all schedule state, tap routes, and action queues strictly attached to a single
//! `(session_id, generation)` instance with zero process-wide mutable state (P12).

use crate::{
    LocalNotification, LocalTrigger, NotificationActionEvent, NotificationCenterCore,
    NotificationError, PACKAGE_ID,
};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry, LeaseId, WaiterId};
use exact_module_door::{CallOrigin, DoorError, ModuleDoor};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::{BTreeMap, VecDeque};

/// Outcome of calling an operation through `ModuleDoor` without discarding queued admissions.
#[derive(Clone, Debug, PartialEq)]
pub enum DoorCallOutcome {
    /// The call ran. The second field holds the calls its release woke that other hosts
    /// queued on the same door; each goes to its own host's `drain_woken`.
    Settled(Json, Woken),
    Queued {
        request_id: u64,
        waiter: WaiterId,
    },
}

/// Calls the door granted a lease to, by request ID, in wake order.
pub type Woken = Vec<(u64, LeaseId)>;

/// Local reminder with an optional validated tap-to-URL route for Notes entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalReminder {
    pub id: String,
    pub channel_id: String,
    pub title: String,
    pub body: String,
    pub trigger: LocalTrigger,
    pub tap_url: Option<String>,
    pub data: Json,
}

fn parse_authority_host(authority: &str) -> Result<String, NotificationError> {
    if authority.is_empty() || authority.contains('@') {
        return Err(NotificationError::InvalidTapUrl(
            "tap URL authority must be a bare host without credentials".into(),
        ));
    }
    if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after_bracket.split_once(']') else {
            return Err(NotificationError::InvalidTapUrl(
                "tap URL IPv6 authority is missing closing `]`".into(),
            ));
        };
        if ipv6.is_empty() {
            return Err(NotificationError::InvalidTapUrl(
                "tap URL IPv6 authority must be non-empty".into(),
            ));
        }
        if !tail.is_empty() {
            let Some(port) = tail.strip_prefix(':') else {
                return Err(NotificationError::InvalidTapUrl(
                    "tap URL IPv6 authority contains invalid trailing characters".into(),
                ));
            };
            if port.is_empty()
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.parse::<u16>().is_err()
            {
                return Err(NotificationError::InvalidTapUrl(
                    "tap URL port must be a valid 16-bit integer".into(),
                ));
            }
        }
        return Ok(format!("[{}]", ipv6.to_ascii_lowercase()));
    }
    if let Some((h, port)) = authority.rsplit_once(':') {
        if h.is_empty()
            || h.contains(':')
            || port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().is_err()
        {
            return Err(NotificationError::InvalidTapUrl(
                "tap URL port must be a valid 16-bit integer".into(),
            ));
        }
        return Ok(h.to_ascii_lowercase());
    }
    Ok(authority.to_ascii_lowercase())
}

fn percent_decode_segment(seg: &str) -> Option<String> {
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let val = u8::from_str_radix(hex, 16).ok()?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn has_dot_segment_traversal(path: &str) -> bool {
    for seg in path.split('/') {
        if seg == "." || seg == ".." {
            return true;
        }
        let Some(decoded) = percent_decode_segment(seg) else {
            return true;
        };
        if decoded == "." || decoded == ".." || decoded.contains(['/', '\\']) {
            return true;
        }
    }
    false
}

/// Validates a notification tap-to-URL target before storing or routing it.
/// Refuses control characters, traversal segments, dangerous schemes (`javascript:`,
/// `data:`, `file:`), and schemes or hosts outside the session allowlist (P13).
pub fn validate_tap_url(
    raw: &str,
    allowed_schemes: &[String],
    allowed_hosts: &[String],
) -> Result<String, NotificationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err(NotificationError::InvalidTapUrl(
            "tap URL must be 1..=2048 bytes; pass a valid app or https route".into(),
        ));
    }
    if trimmed
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || b == b'\\' || b.is_ascii_whitespace())
    {
        return Err(NotificationError::InvalidTapUrl(
            "tap URL contains whitespace, backslashes, or control characters; percent-encode the route".into(),
        ));
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(NotificationError::InvalidTapUrl(
            "tap URL must include an explicit scheme (`scheme://host/path`)".into(),
        ));
    };
    let scheme_lc = scheme.to_ascii_lowercase();
    if matches!(
        scheme_lc.as_str(),
        "javascript" | "data" | "file" | "vbscript"
    ) {
        return Err(NotificationError::InvalidTapUrl(format!(
            "tap URL scheme `{scheme_lc}` is forbidden; use an allowed app or https scheme"
        )));
    }
    if !allowed_schemes
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&scheme_lc))
    {
        return Err(NotificationError::InvalidTapUrl(format!(
            "tap URL scheme `{scheme_lc}` is not in the session allowlist; register the scheme before scheduling"
        )));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = parse_authority_host(authority)?;
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');
    if !allowed_hosts.is_empty()
        && !allowed_hosts.iter().any(|h| {
            h.eq_ignore_ascii_case(&host)
                || h.trim_start_matches('[')
                    .trim_end_matches(']')
                    .eq_ignore_ascii_case(bare_host)
        })
    {
        return Err(NotificationError::InvalidTapUrl(format!(
            "tap URL host `{host}` is outside the session allowlist; add `{host}` to allowed_hosts"
        )));
    }
    let path_part = rest
        .strip_prefix(authority)
        .unwrap_or("")
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    if has_dot_segment_traversal(path_part) {
        return Err(NotificationError::InvalidTapUrl(
            "tap URL path must not contain `.` or `..` traversal segments; normalize the route"
                .into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Session-scoped native notifications host for the Beta `local` slice.
pub struct NativeNotificationsHost {
    session_id: u64,
    generation: u64,
    destroyed: bool,
    allowed_schemes: Vec<String>,
    allowed_hosts: Vec<String>,
    core: NotificationCenterCore,
    scheduled: BTreeMap<String, LocalReminder>,
    routed_taps: Vec<NotificationActionEvent>,
    queued: BTreeMap<u64, (String, BTreeMap<String, Json>)>,
    resumed: Vec<(u64, Result<Json, DoorError>)>,
}

impl NativeNotificationsHost {
    pub fn new(
        session_id: u64,
        generation: u64,
        allowed_schemes: Vec<String>,
        allowed_hosts: Vec<String>,
    ) -> Self {
        Self {
            session_id,
            generation,
            destroyed: false,
            allowed_schemes,
            allowed_hosts,
            core: NotificationCenterCore::default(),
            scheduled: BTreeMap::new(),
            routed_taps: Vec::new(),
            queued: BTreeMap::new(),
            resumed: Vec::new(),
        }
    }

    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    /// Namespaced OS request identifier isolating this `(session_id, generation)` instance.
    pub fn scoped_identifier(&self, id: &str) -> String {
        format!("exact.{}.{}.{id}", self.session_id, self.generation)
    }

    pub fn upsert_channel(
        &mut self,
        id: &str,
        name: &str,
        importance: u8,
        sound: Option<String>,
        apply_hatch: bool,
    ) -> Result<(), NotificationError> {
        if self.destroyed {
            return Err(NotificationError::Destroyed);
        }
        self.core
            .upsert_channel(id, name, importance, sound, apply_hatch)?;
        Ok(())
    }

    /// Schedules a local reminder after validating its trigger, channel, and optional tap URL.
    pub fn schedule_reminder(&mut self, reminder: LocalReminder) -> Result<(), NotificationError> {
        if self.destroyed {
            return Err(NotificationError::Destroyed);
        }
        if reminder.id.trim().is_empty() || reminder.id.len() > 128 {
            return Err(NotificationError::InvalidTrigger(
                "reminder id must be 1..=128 non-empty bytes".into(),
            ));
        }
        if let Some(ref url) = reminder.tap_url {
            validate_tap_url(url, &self.allowed_schemes, &self.allowed_hosts)?;
        }
        let local = LocalNotification {
            id: reminder.id.clone(),
            channel_id: reminder.channel_id.clone(),
            title: reminder.title.clone(),
            body: reminder.body.clone(),
            trigger: reminder.trigger.clone(),
            attachment_uri: None,
            data: reminder.data.clone(),
        };
        self.core.schedule_local(local)?;
        self.scheduled.insert(reminder.id.clone(), reminder);
        Ok(())
    }

    /// Cancels a scheduled reminder owned by this session.
    pub fn cancel_reminder(&mut self, id: &str) -> Result<bool, NotificationError> {
        if self.destroyed {
            return Err(NotificationError::Destroyed);
        }
        let removed_sched = self.scheduled.remove(id).is_some();
        let removed_core = self.core.clear_delivered(id);
        Ok(removed_sched || removed_core)
    }

    pub fn scheduled_ids(&self) -> Vec<String> {
        self.scheduled.keys().cloned().collect()
    }

    /// Delivers a local notification tap or action through the unified pipeline,
    /// validating any tap-to-URL payload before emitting the route.
    pub fn deliver_tap(
        &mut self,
        id: &str,
        action_id: &str,
        foreground: bool,
        navigate_override: Option<String>,
    ) -> Result<Option<String>, NotificationError> {
        if self.destroyed {
            return Err(NotificationError::Destroyed);
        }
        let reminder = self.scheduled.get(id);
        let raw_navigate = navigate_override.or_else(|| reminder.and_then(|r| r.tap_url.clone()));
        let validated_navigate = raw_navigate
            .map(|url| validate_tap_url(&url, &self.allowed_schemes, &self.allowed_hosts))
            .transpose()?;
        let data = reminder.map_or(Json::Null, |r| r.data.clone());
        let event = NotificationActionEvent {
            notification_id: id.into(),
            action_id: action_id.into(),
            foreground,
            navigate: validated_navigate.clone(),
            data,
        };
        self.core.handle_tap_or_action(event.clone())?;
        self.routed_taps.push(event);
        Ok(validated_navigate)
    }

    pub fn drain_actions(&mut self) -> Vec<Json> {
        self.core.drain_actions()
    }

    pub fn routed_taps(&self) -> &[NotificationActionEvent] {
        &self.routed_taps
    }

    /// Executes an operation through `ModuleDoor` under `Binding::Real`, keeping
    /// the door trace alphabet identical to `NotificationsReducer` (LLP 1172.008 E12).
    /// Only runs edge work on `Admission::Acquired(_) | Admission::Inherited(_)`;
    /// preserves `Admission::Queued(_)` without running or falsely failing the call.
    pub fn call_through_door(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        operation: &str,
        args: BTreeMap<String, Json>,
        owner: u64,
        origin: CallOrigin,
    ) -> Result<DoorCallOutcome, DoorError> {
        if self.destroyed {
            return Err(DoorError::SessionDestroyed {
                session_id: self.session_id,
            });
        }
        let (ctx, admission) = door.admit_call(
            coords, PACKAGE_ID, operation, &args, owner, origin, false, true, false, None, None,
        )?;
        if let Admission::Queued(waiter) = admission {
            self.queued
                .insert(ctx.request_id, (operation.to_string(), args));
            return Ok(DoorCallOutcome::Queued {
                request_id: ctx.request_id,
                waiter,
            });
        }
        let outcome = self.run_operation(operation, &args);
        let woken = door.deliver_reply(coords, ctx.request_id, &settled_reply(&outcome))?;
        let elsewhere = self.drain_woken(door, coords, woken);
        outcome.map(|value| DoorCallOutcome::Settled(value, elsewhere))
    }

    /// Runs queued calls whose lease was granted when an earlier call settled.
    /// After `destroy()` a woken call is answered with an error so its lease is released.
    /// Returns the granted calls this host did not queue, for their own hosts to run;
    /// entries already settled or cancelled are dropped.
    pub fn drain_woken(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        woken: Woken,
    ) -> Woken {
        let mut elsewhere = Vec::new();
        let mut pending: VecDeque<(u64, LeaseId)> = woken.into();
        while let Some((request_id, lease)) = pending.pop_front() {
            let Some((operation, args)) = self.queued.remove(&request_id) else {
                if door.holds_grant(request_id, lease) {
                    elsewhere.push((request_id, lease));
                }
                continue;
            };
            let outcome = if self.destroyed {
                Err(DoorError::SessionDestroyed {
                    session_id: self.session_id,
                })
            } else {
                self.run_operation(&operation, &args)
            };
            match door.deliver_reply(coords, request_id, &settled_reply(&outcome)) {
                Ok(more) => {
                    pending.extend(more);
                    self.resumed.push((request_id, outcome));
                }
                Err(err) => self.resumed.push((request_id, Err(err))),
            }
        }
        elsewhere
    }

    /// Outcomes of queued calls that ran after their lease was granted.
    pub fn take_resumed(&mut self) -> Vec<(u64, Result<Json, DoorError>)> {
        std::mem::take(&mut self.resumed)
    }

    /// Cancels a queued call without acquiring any lease (LLP 1172.008 E2). If the door
    /// had already granted it a lease, the release runs the queued calls it wakes here and
    /// returns those other hosts queued. `None` when this host did not queue it.
    pub fn cancel_queued(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        request_id: u64,
    ) -> Option<Woken> {
        self.queued.remove(&request_id)?;
        let woken = door.cancel_call(coords, request_id);
        Some(self.drain_woken(door, coords, woken))
    }

    /// Cancels every queued call, releasing any lease already granted to one, then tears
    /// the host down. Returns the calls those releases granted that other hosts queued,
    /// for their hosts to run.
    pub fn destroy_through_door(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Woken {
        let mut woken = Vec::new();
        for request_id in std::mem::take(&mut self.queued).into_keys() {
            woken.extend(door.cancel_call(coords, request_id));
        }
        self.destroy();
        woken.retain(|&(id, lease)| door.holds_grant(id, lease));
        woken
    }

    fn run_operation(
        &mut self,
        operation: &str,
        args: &BTreeMap<String, Json>,
    ) -> Result<Json, DoorError> {
        let text = |key: &str| {
            args.get(key)
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string()
        };
        match operation {
            "scheduleLocal" => self
                .schedule_reminder(LocalReminder {
                    id: text("id"),
                    channel_id: "default".into(),
                    title: text("title"),
                    body: String::new(),
                    trigger: LocalTrigger::Immediate,
                    tap_url: None,
                    data: Json::Null,
                })
                .map(|()| Json::Null)
                .map_err(|err| DoorError::Custom {
                    code: "InvalidTrigger".into(),
                    message: format!("{err:?}"),
                }),
            // The `push` slice is deferred to 1.0 GA (LLP 1209.003 D1); the Real host
            // refuses it rather than answering with a placeholder token.
            "subscribePush" | "unsubscribePush" => Err(DoorError::Custom {
                code: "DeferredToGa".into(),
                message: format!(
                    "`{operation}` belongs to the notifications `push` slice, deferred to 1.0 GA \
                     (LLP 1209.003 D1); the Beta Real host serves only the `local` slice"
                ),
            }),
            other => Err(DoorError::Custom {
                code: "UnknownOperation".into(),
                message: format!("unsupported notifications operation `{other}`"),
            }),
        }
    }

    /// Deterministic teardown cancelling this session's scheduled reminders and
    /// clearing streams and tap routes without affecting other sessions (P12, E9).
    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.scheduled.clear();
        self.routed_taps.clear();
        self.core.destroy();
    }
}

fn settled_reply(outcome: &Result<Json, DoorError>) -> Result<Json, String> {
    outcome.clone().map_err(|e| format!("{e:?}"))
}
