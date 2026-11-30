//! Replay each prefix on the executor. Driver events establish native completion independently
//! of the executor's choice of release rule.
use super::presentation_model::{Answer, Call, Event, State};
use super::*;
use surface_boundary::{Boundary, Event as Native, Profile};

fn boundary(cx: &ffi::Context, f: impl FnOnce(&mut Boundary)) {
    f(cx.trace.borrow_mut().boundary.as_mut().unwrap());
}

struct Driver {
    root: Rc<ffi::Context>,
    start: State,
}

fn install(d: &VulkanDevice, fenced: bool) {
    d.cx.trace.borrow_mut().boundary = Some(Boundary {
        profile: if fenced {
            Profile::Fenced
        } else {
            Profile::Immediate
        },
        native_fences: fenced,
        ..Default::default()
    });
}

const RESIZED: Size = Size {
    width: 17,
    height: 13,
};

fn texture(d: &mut VulkanDevice) {
    let mut resources = setup(0, SIZE, d.generation());
    resources.commands.truncate(2);
    resources.commands.extend(
        setup(1, RESIZED, d.generation())
            .commands
            .into_iter()
            .take(2),
    );
    d.submit(SubmissionId(0), &resources);
    if !d.flight.is_empty() {
        d.cx.wait(d.serial).unwrap();
    }
    committed(&d.poll(), 0);
}

fn instance() -> Driver {
    let caps = Capabilities::default();
    let fenced = match std::env::var("EXACT_VULKAN_WALK_WSI").as_deref() {
        Ok("core") => false,
        Ok("fenced") => true,
        _ => crate::profile_tests::extension(ash::ext::swapchain_maintenance1::NAME),
    };
    let root = ffi::Context::walk_context(fenced, caps).unwrap();
    let mut probe = VulkanDevice::from_context(root.clone(), caps, true, false);
    install(&probe, fenced);
    attach(&mut probe, 0);
    assert_eq!(probe.cx.present_fences(), fenced, "walk WSI support");
    let images = probe.surfaces[&0].account().unwrap().finished.len();
    texture(&mut probe);
    let order = std::array::from_fn(|id| {
        probe.submit(SubmissionId(id as u64 + 1), &frame(vec![present(0)]));
        probe.cx.wait(probe.serial).unwrap();
        committed(&probe.poll(), id as u64 + 1);
        let t = probe.cx.trace.borrow();
        let b = t.boundary.as_ref().unwrap();
        if fenced {
            assert!(
                b.events
                    .iter()
                    .any(|e| matches!(e, Native::PresentFence(_, _, _, true))),
                "missing native present fence"
            );
        }
        b.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Native::Acquire(_, i, _) => Some(*i),
                _ => None,
            })
            .unwrap()
    });
    drop(probe);
    Driver {
        root,
        start: State {
            fenced,
            busy: !fenced,
            ..State::with_images(fenced, images, order)
        },
    }
}

fn fixture(driver: &Driver) -> VulkanDevice {
    let caps = Capabilities::default();
    let mut d =
        VulkanDevice::from_context(driver.root.reopen(false, caps).unwrap(), caps, true, false);
    install(&d, driver.start.fenced);
    texture(&mut d);
    attach(&mut d, 0);
    attach(&mut d, 1);
    d.submit(SubmissionId(1), &frame(vec![present(0)]));
    d.cx.wait(d.serial).unwrap();
    committed(&d.poll(), 1);
    if driver.start.busy {
        fill_slots(&mut d);
    }
    d
}

fn fill_slots(d: &mut VulkanDevice) {
    d.cx.trace.borrow_mut().held = Some((d.completed, 0));
    for id in 2..5 {
        d.submit(SubmissionId(id), &frame(draw(0, d.generation(), 42)));
    }
    assert_eq!(d.flight.len(), 3);
    // Let the physical work complete. The driver double withholds the completion
    // reads until the executor performs the bounded wait.
    d.cx.queue_idle().unwrap();
}

fn native_lifetime(b: &Boundary, closed: bool) -> Result<(), &'static str> {
    use ash::vk::Handle as _;
    use std::collections::BTreeSet;
    let mut live = BTreeSet::new();
    let mut pending = BTreeMap::new();
    let mut acquisitions = BTreeSet::new();
    let mut fences = BTreeMap::new();
    let mut idle = None;
    let mut submitted = 0;
    for (order, e) in b.events.iter().enumerate() {
        match e {
            Native::NewChain(chain, ..) => {
                live.insert(*chain);
            }
            Native::Submit(serial, ..) => submitted = *serial,
            Native::DriverPresent(chain, semaphore, fence) => {
                pending.insert(order, (*chain, *semaphore, *fence, submitted));
            }
            Native::AcquireFence(_, _, fence) | Native::PrivateAcquire(_, fence) => {
                acquisitions.insert(*fence);
            }
            Native::PresentFence(chain, image, fence, given) => {
                if b.native_fences && !*given {
                    return Err("present did not pass its native fence");
                }
                if fences
                    .insert(*fence, ((*chain, *image), *given, order, submitted))
                    .is_some()
                {
                    return Err("rearmed an unfinished fence");
                }
            }
            Native::FenceSignalled(fence) => {
                acquisitions.remove(fence);
                if let Some((_, given, at, submit)) = fences.remove(fence) {
                    if b.simulates_fences() && !idle.is_some_and(|(i, n)| i >= at && n >= submit) {
                        return Err("simulated signal before native idle");
                    }
                    if given {
                        pending.retain(|_, (_, _, native, _)| *native != Some(*fence));
                    }
                }
            }
            Native::QueueIdle(through) => {
                idle = Some((order, *through));
                pending.retain(|_, (_, _, native, serial)| native.is_some() || *serial > *through);
            }
            Native::DestroySync(vk::ObjectType::SEMAPHORE, raw)
                if pending.values().any(|(_, s, _, _)| s.as_raw() == *raw) =>
            {
                return Err("destroyed a present semaphore before native completion");
            }
            Native::DestroySync(vk::ObjectType::FENCE, raw)
                if acquisitions
                    .iter()
                    .chain(fences.keys())
                    .any(|f| f.as_raw() == *raw) =>
            {
                return Err("destroyed a pending WSI fence");
            }
            Native::TerminalLoss => {
                acquisitions.clear();
                pending.clear();
                fences.clear();
            }
            Native::Release(chain, _) => {
                if pending.values().any(|(c, _, _, _)| c == chain)
                    || fences.values().any(|((c, _), _, _, _)| c == chain)
                {
                    return Err("destroyed before native present completion");
                }
                if !live.remove(chain) {
                    return Err("destroyed outside the generation");
                }
            }
            _ => (),
        }
    }
    if closed && !live.is_empty() {
        return Err("old chains survived closure");
    }
    Ok(())
}

type Handles = [[Option<vk::SwapchainKHR>; 2]; 2];

fn handles(d: &VulkanDevice) -> Handles {
    [0, 1].map(|id| d.surfaces.get(&id).map_or([None; 2], |s| s.handles()))
}

// Every old chain either moved to the predicted position, was destroyed in this
// operation, or belongs to the one generation explicitly given up by final closure.
fn owners(
    before: State,
    old: Handles,
    after: State,
    new: Handles,
    events: &[Native],
) -> Result<(), &'static str> {
    for (id, window) in before.windows.into_iter().enumerate() {
        let Some(window) = window else { continue };
        let next = after.windows[id].map_or([None; 2], |s| s.chains());
        for (slot, chain) in window.chains().into_iter().enumerate() {
            let Some(chain) = chain else { continue };
            let handle = old[id][slot].ok_or("missing modeled chain")?;
            let released = events
                .iter()
                .any(|e| matches!(e, Native::Release(c, _) if *c == handle));
            let survivor = (before.generation == after.generation)
                .then(|| {
                    next.iter()
                        .position(|c| c.is_some_and(|c| c.revision == chain.revision))
                })
                .flatten();
            if let Some(slot) = survivor {
                if released || new[id][slot] != Some(handle) {
                    return Err("released or substituted a surviving chain");
                }
            } else if released == after.abandoned {
                return Err("chain release disagrees with generation closure");
            }
        }
    }
    Ok(())
}

fn host_error(d: &VulkanDevice, event: Event, reason: &str, fallback: Answer) -> Answer {
    let attached = d.surfaces.contains_key(&(event.window as u32));
    if let Some((_, result)) = event.deal
        && !reason.contains(&format!("{result:?}"))
    {
        return Answer::Invalid;
    }

    match reason.rsplit_once("fix: ").map(|(_, fix)| fix) {
        Some("recover and rebuild") if d.loss.is_some() => Answer::Recover,
        Some("detach any surface that holds this window, then retry the call")
            if event.call == Call::Attach && !attached =>
        {
            Answer::Refuse
        }
        Some("retry recover_device") if d.loss.is_some() => Answer::Refuse,
        Some(
            "retry the call" | "submit the next frame" | "submit the frame again" | "present again",
        ) if d.loss.is_none() => fallback,
        Some(fix)
            if d.loss.is_none()
                && ((fix.starts_with("detach") && attached)
                    || (fix.starts_with("attach") && !attached)
                    || (fix.starts_with("resize") && attached)) =>
        {
            fallback
        }
        _ => Answer::Invalid,
    }
}

fn execute(d: &mut VulkanDevice, event: Event, replies: &mut Vec<Reply>) -> Answer {
    let Event { call, window, .. } = event;
    let id = SurfaceId(window as u32);
    let generation = d.generation();
    let result = match call {
        Call::Recover => d.recover_device(),
        Call::RecoverResized => {
            let s = &d.surfaces[&id.0];
            let size = if s.size == SIZE { RESIZED } else { SIZE };
            s.native.extent.set(Some(vk::Extent2D {
                width: size.width,
                height: size.height,
            }));
            d.recover_device()
        }
        Call::Attach => d.attach_headless_surface(id, SIZE, Format::Bgra8Unorm),
        Call::Resize => {
            let size = if d.surfaces.get(&id.0).is_some_and(|s| s.size == SIZE) {
                RESIZED
            } else {
                SIZE
            };
            d.resize_surface(id, size)
        }
        Call::Detach => d.detach_surface(id),
        Call::Frame | Call::Present => {
            let commands = if call == Call::Present {
                vec![Command::Present {
                    target: PresentTarget::Surface {
                        surface: id,
                        texture: Handle::new(
                            u32::from(d.surfaces.get(&id.0).is_some_and(|s| s.size == RESIZED)),
                            generation,
                        ),
                    },
                }]
            } else {
                draw(0, generation, 42)
            };
            let serial = d.serial;
            d.submit(SubmissionId(7), &frame(commands));
            if d.loss.is_none() && d.serial != serial {
                d.cx.wait(d.serial).unwrap();
            }
            let mut answer = Answer::Success;
            *replies = d.poll();
            for r in replies.iter().filter(|r| r.submission.0 == 7) {
                match &r.body {
                    ReplyBody::Refused(r) => {
                        answer = host_error(d, event, &r.reason, Answer::Refuse)
                    }
                    ReplyBody::Fault { reason, .. } => {
                        answer = host_error(d, event, &reason, Answer::Fault)
                    }
                    ReplyBody::PresentSkipped { .. } if answer == Answer::Success => {
                        answer = Answer::Skip
                    }
                    _ => (),
                }
            }
            return answer;
        }
        Call::Drop => unreachable!(),
    };
    *replies = d.poll();
    result.as_ref().map_or_else(
        |r| host_error(d, event, r, Answer::Refuse),
        |_| Answer::Success,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Seed {
    None,
    UseAfterBound,
    KeepWindow,
}

fn replay(root: &Driver, path: &[Event], seed: Seed) -> Result<(), String> {
    let mut state = root.start;
    let mut device = Some(fixture(root));
    let mut traces = vec![device.as_ref().unwrap().cx.trace.clone()];
    for &event in path {
        // Directed longer paths can deliver the next frame after all three slots fill.
        if !state.busy
            && event.call == Call::Frame
            && event.deal.is_some_and(|(p, _)| p == ffi::Point::Wait)
        {
            fill_slots(device.as_mut().unwrap());
            state.busy = true;
        }
        let d = device.as_mut().unwrap();
        let old = d.cx.clone();
        let former = handles(d);
        let start_order = old.trace.borrow().boundary.as_ref().unwrap().events.len();
        let was_lost = d.loss.is_some();
        let serial = d.serial;
        if was_lost && event.call == Call::Resize && seed == Seed::UseAfterBound {
            d.loss = None;
        }
        let _kept = if matches!(event.call, Call::Recover | Call::RecoverResized)
            && was_lost
            && seed == Seed::KeepWindow
        {
            d.surfaces.remove(&1)
        } else {
            None
        };
        boundary(&old, |b| {
            let last = event.deal.map(|(p, r)| (p, event.occurrence, r));
            b.armed = event.first.or(last);
            b.following = event.first.and(last);
            b.fired.clear();
            b.received.clear();
        });
        let calls = old.trace.borrow().boundary.as_ref().unwrap().calls.len();
        let previous = state;
        let want = state.step(event);
        state.check(previous, event, want)?;
        let mut replies = Vec::new();
        let got = if event.call == Call::Drop {
            drop(device.take());
            Answer::Success
        } else {
            execute(d, event, &mut replies)
        };
        let trace = old.trace.borrow();
        let b = trace.boundary.as_ref().unwrap();
        let notices: Vec<_> = replies
            .iter()
            .filter_map(|r| match r.body {
                ReplyBody::DeviceLost { generation } => Some((r.generation, generation)),
                _ => None,
            })
            .collect();
        let expected_notice = !was_lost && state.loss.is_some() && !state.dropped;
        if notices.len() != usize::from(expected_notice)
            || notices
                .iter()
                .any(|&pair| pair != (previous.generation, previous.generation))
        {
            return Err("host generation loss notice".into());
        }
        if was_lost
            && !matches!(
                event.call,
                Call::Recover | Call::RecoverResized | Call::Drop
            )
            && b.calls.len() != calls
        {
            return Err("native call on a lost generation".into());
        }
        if let Some(next) = &b.next {
            traces.push(next.clone());
        }
        let next = b.next.as_ref().map(|t| t.borrow());
        let next_boundary = next.as_ref().and_then(|t| t.boundary.as_ref());
        let first = event.first.map(|(p, _, r)| (p, r));
        for deal in first.into_iter().chain(event.deal) {
            let mut count = 0;
            for boundary in std::iter::once(b).chain(next_boundary) {
                if boundary.credited(deal)? {
                    count += boundary.fired.iter().filter(|d| **d == deal).count();
                }
            }
            let expected = usize::from(first == Some(deal)) + usize::from(event.deal == Some(deal));
            if count != expected {
                return Err(format!("undelivered {:?} {:?}", deal.0, deal.1));
            }
        }
        if state.dropped {
            if b.abandoned != state.abandoned {
                return Err("host abandonment notice".into());
            }
        }
        native_lifetime(
            b,
            (state.dropped && !b.abandoned)
                || matches!(event.call, Call::Recover | Call::RecoverResized)
                    && !state.loss.is_some()
                    && got == Answer::Success,
        )?;
        if let Some(d) = &device {
            if d.loss.is_some() != state.loss.is_some() {
                return Err(format!("generation loss after {:?}", event.call));
            }
            if let (Some(expected), Some(reason)) = (state.loss, &d.loss)
                && !reason.contains(&format!("{expected:?}"))
            {
                return Err("sticky native loss reason".into());
            }
            if d.generation() != state.generation {
                return Err("generation number".into());
            }
            for (id, surface) in state.windows.iter().enumerate() {
                let actual = d.surfaces.get(&(id as u32));
                if surface.is_some() != actual.is_some() {
                    return Err("recovery lost an attached window".into());
                }
                if let (Some(surface), Some(actual)) = (surface, actual) {
                    if (actual.size == RESIZED) != surface.resized {
                        return Err("host extent".into());
                    }
                    let account = actual.account();
                    if account.is_some() != surface.current.is_some() {
                        return Err("current chain".into());
                    }
                    if let (Some(a), Some(c)) = (account, surface.current) {
                        if (a.pending.is_some(), a.acquire_fence)
                            != (c.holding_image, c.acquire_fence)
                        {
                            return Err(format!("acquisition obligations after {:?}", event.call));
                        }
                    }
                    if actual.status_flags()
                        != (
                            surface.status == presentation_model::Status::Recreate,
                            surface.status == presentation_model::Status::SurfaceLost,
                        )
                    {
                        return Err("surface status".into());
                    }
                    if actual.fence_masks() != surface.chains().map(|c| c.map(|c| c.fences)) {
                        return Err(format!(
                            "per-image fence obligations after {:?}",
                            event.call
                        ));
                    }
                    // Read idle coverage from the queue's actual serial and present order.
                    let live = next_boundary.unwrap_or(b);
                    for (handle, chain) in actual.handles().into_iter().zip(surface.chains()) {
                        let Some(chain) = chain else { continue };
                        let handle = handle.ok_or("modeled chain missing")?;
                        let mut serial = 0;
                        let mut last = None;
                        let mut covered = false;
                        for e in &live.events {
                            match e {
                                Native::NewChain(c, ..) if *c == handle => {
                                    last = None;
                                    covered = false;
                                }
                                Native::Submit(n, ..) => serial = *n,
                                Native::DriverPresent(c, ..) if *c == handle => {
                                    last = Some(serial);
                                    covered = false;
                                }
                                Native::QueueIdle(n) if last.is_some_and(|s| s <= *n) => {
                                    covered = true
                                }
                                _ => (),
                            }
                        }
                        if chain.idle != covered {
                            return Err(format!("queue idle coverage after {:?}", event.call));
                        }
                    }
                }
            }
            if was_lost
                && !matches!(event.call, Call::Recover | Call::RecoverResized)
                && d.serial != serial
            {
                return Err("submitted to lost generation".into());
            }
        }
        drop(next);
        let remaining = device.as_ref().map_or([[None; 2]; 2], handles);
        owners(previous, former, state, remaining, &b.events[start_order..])?;
        if got != want {
            return Err(format!("host {got:?} expected {want:?}"));
        }
        if matches!(event.call, Call::Recover | Call::RecoverResized) && got == Answer::Success {
            let d = device.as_mut().unwrap();
            boundary(&d.cx, |b| b.armed = None);
            texture(d);
        }
    }
    drop(device);
    let mut abandoned = false;
    let mut owned = 0i64;
    for trace in traces {
        let t = trace.borrow();
        let b = t.boundary.as_ref().unwrap();
        native_lifetime(b, !b.abandoned)?;
        b.check_releases()?;
        owned += t.created as i64 - t.destroyed as i64;
        abandoned |= b.abandoned;
    }
    if abandoned != (state.abandoned || state.unarmed()) {
        return Err("unexpected final abandonment".into());
    }
    if !abandoned && owned != 0 {
        return Err("native owners after healthy closure".into());
    }
    let mut messages = root.root.take_diagnostics();
    if root.root.fixed_fifo() {
        // This headless surface reports no compatible modes. A fixed FIFO chain must
        // omit the optional list that best practices recommends to switching clients.
        messages.retain(|m| !(m.starts_with("WARNING:") && m.contains("[ UNASSIGNED-BestPractices-vkCreateSwapchainKHR-no-VkSwapchainPresentModesCreateInfoEXT-provided ]")));
    }
    if !messages.is_empty() {
        return Err(format!("validation {}", messages.join(" ")));
    }
    Ok(())
}

#[derive(Default)]
struct Reading {
    states: std::collections::BTreeSet<State>,
    sequences: usize,
    differences: usize,
    abandonments: usize,
    first: BTreeMap<String, Vec<Event>>,
}

fn visit(root: &Driver, state: State, path: &mut Vec<Event>, depth: usize, reading: &mut Reading) {
    reading.states.insert(state);
    if !path.is_empty() {
        reading.sequences += 1;
        reading.abandonments += usize::from(state.abandoned || state.unarmed());
        if let Err(reason) = replay(root, path, Seed::None) {
            reading.differences += 1;
            reading.first.entry(reason).or_insert_with(|| path.clone());
        }
    }
    if path.len() == depth {
        return;
    }
    for event in state.events() {
        path.push(event);
        let mut next = state;
        next.step(event);
        visit(root, next, path, depth, reading);
        path.pop();
    }
}

fn subtree_log(prefix: usize) -> String {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "surfaces::walk::presentation_subtree",
            "--nocapture",
        ])
        .env("EXACT_VULKAN_WALK_PREFIX", prefix.to_string())
        .output()
        .unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    log
}

fn whole(depth: usize) {
    let start = instance().start;
    let mut states = std::collections::BTreeSet::from([start]);
    let (mut sequences, mut differences) = (0, 0);
    let mut first = BTreeMap::new();
    // A failed final wait can retain a native generation until process exit.
    let events = start.events();
    for (group, batch) in events.chunks(4).enumerate() {
        let logs = std::thread::scope(|scope| {
            let children: Vec<_> = (0..batch.len())
                .map(|i| scope.spawn(move || subtree_log(4 * group + i)))
                .collect();
            children
                .into_iter()
                .map(|child| child.join().unwrap())
                .collect::<Vec<_>>()
        });
        for (i, (&event, log)) in batch.iter().zip(logs).enumerate() {
            let prefix = 4 * group + i;
            let notices = log
                .lines()
                .filter(|s| {
                    s.starts_with("Vulkan generation ")
                        && s.contains("abandoned until process exit")
                })
                .count();
            let expected_notices: usize = log
                .lines()
                .find_map(|s| s.strip_prefix("abandonments "))
                .unwrap()
                .parse()
                .unwrap();
            let counts = log
                .lines()
                .find_map(|s| s.strip_prefix("sequences "))
                .unwrap();
            let (n, d) = counts.split_once(' ').unwrap();
            if d == "0" {
                assert_eq!(
                    notices, expected_notices,
                    "host diagnostic count in subtree {prefix}"
                );
            }
            let mut next = start;
            next.step(event);
            let mut expected = count_states(next, depth - 1, &mut states);
            if depth == 2 {
                for compound in start.continuations(event) {
                    let mut s = start;
                    s.step(compound);
                    states.insert(s);
                    expected += 1;
                }
            }
            assert_eq!(
                n.parse::<usize>().unwrap(),
                expected,
                "incomplete subtree {prefix}"
            );
            sequences += expected;
            differences += d.parse::<usize>().unwrap();
            for line in log.lines().filter_map(|s| s.strip_prefix("difference ")) {
                let (reason, path) = line.split_once('\t').unwrap();
                first
                    .entry(reason.to_owned())
                    .or_insert_with(|| path.to_owned());
            }
        }
    }
    let driver = instance();
    if driver.root.fixed_fifo() {
        eprintln!(
            "Native fences on fixed FIFO; the headless surface has no compatible list. The omitted mode-list best-practices advisory is expected."
        );
    }
    for (name, result) in witnesses::walk(&driver) {
        sequences += 1;
        if let Err(reason) = result {
            differences += 1;
            eprintln!("difference {name}: {reason}");
        }
    }
    for (reason, path) in first {
        eprintln!("{reason}: {path}");
    }
    eprintln!(
        "depth {depth}, {sequences} sequences, {} states, {differences} differences",
        states.len()
    );
    assert_eq!(differences, 0);
}

const DEPTH: usize = 2;

#[test]
#[ignore = "one subprocess per subtree of the whole walk"]
fn presentation_subtree() {
    let selected = std::env::var("EXACT_VULKAN_WALK_PREFIX").ok();
    let prefix = selected.as_ref().map_or(0, |s| s.parse::<usize>().unwrap());
    let driver = instance();
    let mut state = driver.start;
    let event = state.events()[prefix];
    state.step(event);
    let mut reading = Reading::default();
    visit(&driver, state, &mut vec![event], DEPTH, &mut reading);
    if DEPTH == 2 {
        for compound in driver.start.continuations(event) {
            let mut s = driver.start;
            s.step(compound);
            visit(&driver, s, &mut vec![compound], 1, &mut reading);
        }
    }
    eprintln!("sequences {} {}", reading.sequences, reading.differences);
    eprintln!("abandonments {}", reading.abandonments);
    for (reason, path) in reading.first {
        eprintln!("difference {reason}\t{path:?}");
    }
    if selected.is_none() {
        assert_eq!(reading.differences, 0);
    }
}

fn count_states(
    state: State,
    remaining: usize,
    states: &mut std::collections::BTreeSet<State>,
) -> usize {
    let mut sequences = 1;
    states.insert(state);
    if remaining != 0 {
        for event in state.events() {
            let mut next = state;
            next.step(event);
            sequences += count_states(next, remaining - 1, states);
        }
    }
    sequences
}

#[test]
#[ignore = "requires headless Vulkan"]
fn whole_presentation_walk() {
    whole(DEPTH);
}

#[test]
#[ignore = "requires headless Vulkan"]
fn blocking_presentation_walk() {
    let mut reading = Reading::default();
    let driver = instance();
    visit(&driver, driver.start, &mut vec![], 1, &mut reading);
    eprintln!(
        "depth 1, {} sequences, {} states, {} differences: {:?}",
        reading.sequences,
        reading.states.len(),
        reading.differences,
        reading.first
    );
    assert_eq!(reading.differences, 0);
}

#[test]
#[ignore = "requires headless Vulkan"]
fn seeded_credit_for_a_result_the_executor_did_not_receive() {
    use ffi::Point;
    use vk::Result as R;
    let mut d = fixture(&instance());
    let deal = (Point::Acquire, R::SUBOPTIMAL_KHR);
    boundary(&d.cx, |b| {
        b.armed = Some((deal.0, 0, deal.1));
        b.acquire_result = Some(R::TIMEOUT);
        b.fired.clear();
        b.received.clear();
    });
    let event = Event {
        call: Call::Present,
        window: 1,
        occurrence: 0,
        first: None,
        deal: Some((Point::Acquire, R::TIMEOUT)),
    };
    assert_eq!(execute(&mut d, event, &mut vec![]), Answer::Recover);
    boundary(&d.cx, |b| {
        assert!(b.received.contains(&(Point::Acquire, R::TIMEOUT)));
        assert_eq!(b.credited(deal), Ok(false));
        b.fired.push(deal);
        assert!(
            b.credited(deal)
                .unwrap_err()
                .contains("without a matching return")
        );
    });
}

#[test]
#[ignore = "requires headless Vulkan"]
fn seeded_simulated_signal_is_no_native_destruction_evidence() {
    let mut b = Boundary {
        profile: Profile::Fenced,
        ..Default::default()
    };
    let c = vk::SwapchainKHR::null();
    let f = vk::Fence::null();
    b.events.extend([
        Native::NewChain(c, vk::SurfaceKHR::null(), None),
        Native::Submit(3, vec![], vec![]),
        Native::PresentFence(c, 0, f, false),
        Native::QueueIdle(2),
        Native::FenceSignalled(f),
        Native::Release(c, Some(present::Release::Evidence)),
    ]);
    assert_eq!(
        native_lifetime(&b, false),
        Err("simulated signal before native idle")
    );
}

#[test]
#[ignore = "requires headless Vulkan"]
fn seeded_window_usable_after_a_missed_bound() {
    let late = Event {
        call: Call::Detach,
        window: 0,
        occurrence: 0,
        first: None,
        deal: Some((ffi::Point::Idle, vk::Result::TIMEOUT)),
    };
    let other = Event {
        call: Call::Resize,
        window: 1,
        occurrence: 0,
        first: None,
        deal: None,
    };
    let path = [late, other];
    replay(&instance(), &path, Seed::None).unwrap();
    assert_eq!(
        replay(&instance(), &path, Seed::UseAfterBound).unwrap_err(),
        "native call on a lost generation"
    );
}

#[test]
#[ignore = "requires headless Vulkan"]
fn seeded_window_kept_across_recovery() {
    let late = Event {
        call: Call::Detach,
        window: 0,
        occurrence: 0,
        first: None,
        deal: Some((ffi::Point::Idle, vk::Result::TIMEOUT)),
    };
    let recover = Event {
        call: Call::Recover,
        window: 0,
        occurrence: 0,
        first: None,
        deal: None,
    };
    let path = [late, recover];
    replay(&instance(), &path, Seed::None).unwrap();
    assert_eq!(
        replay(&instance(), &path, Seed::KeepWindow).unwrap_err(),
        "old chains survived closure"
    );
}

#[test]
#[ignore = "requires headless Vulkan"]
fn continuing_native_results_in_one_host_call() {
    let driver = instance();
    let mut reading = Reading::default();
    for first in driver.start.events() {
        for event in driver.start.continuations(first) {
            let mut state = driver.start;
            state.step(event);
            visit(&driver, state, &mut vec![event], 1, &mut reading);
        }
    }
    assert_eq!(reading.differences, 0, "{:?}", reading.first);
}

#[path = "presentation_witnesses.rs"]
mod witnesses;
