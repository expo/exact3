//! What a refusal is expected to be. The current engine tells a host that it refused and
//! not why, so the expectation comes from what it runs: each body of a case's plan (a
//! slot's initializer, an action, the shown derive) is evaluated by `exact_runner::vm` on
//! the values the engines committed, each write is held to its slot's declared type, and
//! the router a turn would commit is read by the current engine's router and asked of the
//! location table. A refusal on the core must be of the kind this gives: the trap of the
//! same body at the same byte, the slot, or the location table's refusal. The model holds
//! slots and nothing else; it commits an action's writes only when the engines did.
use super::*;
use exact_plan::{ActionsId, Value};
use exact_runner::{runner::Routing, vm};

/// Why a turn is refused: the kind the model expects, and the kind the core reported.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// A body trapped, the action's or a shown derive's on the written slots: the trap as
    /// printed, with the function at its byte.
    Trap(String),
    /// A written value is not of its slot's declared type: the slot.
    SlotType(String),
    /// The location table refuses the top visit of the router the turn would commit, or
    /// the value is no router of the table.
    Location,
    /// A refusal of no kind the model expects, as the core printed it.
    Other(String),
}

impl Refusal {
    /// The kinds a model expects, in the ledger's order.
    pub const KINDS: [&'static str; 3] = ["trap", "location", "slot type"];

    pub fn kind(&self) -> Option<usize> {
        match self {
            Self::Trap(_) => Some(0),
            Self::Location => Some(1),
            Self::SlotType(_) => Some(2),
            Self::Other(_) => None,
        }
    }
}

pub struct Model<'p> {
    plan: &'p Plan,
    strings: vm::Strings,
    router: Option<Box<dyn Routing>>,
    slots: Vec<Value>,
}

/// A trap as printed, with the function at its byte.
fn printed(code: &[u8], trap: &impl std::fmt::Debug) -> String {
    let text = format!("{trap:?}");
    let function = function_at(code, pc_of(&text));
    format!("{text} in {function}")
}

/// The function a trap names by its byte: the roster function of a call, else the opcode.
pub fn function_at(code: &[u8], pc: usize) -> String {
    match vm::instructions(code).flatten().find(|i| i.pc == pc) {
        Some(i) if i.op == Opcode::Call => Stdlib::ALL[i.args[0] as usize].name().into(),
        Some(i) => format!("{:?}", i.op),
        None => "no instruction".into(),
    }
}

impl<'p> Model<'p> {
    fn eval(&self, code: &[u8], slots: &[Value], params: &[Value]) -> Result<vm::Outcome, String> {
        let writes: Vec<u32> = (0..slots.len() as u32).collect();
        let env = vm::Env {
            demand: None,
            plan: self.plan,
            strings: &self.strings,
            router: self.router.as_deref(),
            lists: Some(&exact_runner::LISTS),
            format: Some(exact_runner::formatting),
            geometry: None,
            slots,
            derives: &[],
            resources: (&[]).into(),
            params,
            frames: &[],
            now_ms: 0.,
            pending_resources: (&[]).into(),
            current_resources: (&[]).into(),
            failed_resources: (&[]).into(),
            failed_why: (&[]).into(),
            pending_mutations: &[],
            failed_mutations: &[],
            store_dependent_derives: &[],
            store_dependent_resources: (&[]).into(),
        };
        vm::eval(code, &env, &writes).map_err(|trap| printed(code, &trap))
    }

    /// The slots from their initializers in order, or the first refusal as the core words
    /// it: the slot and its trap.
    pub fn boot(plan: &'p Plan) -> Result<Self, String> {
        let mut model = Model {
            plan,
            strings: vm::intern(plan),
            router: exact_runner::runner::routing(plan).map_err(|e| format!("{e:?}"))?,
            slots: vec![Value::Unit; plan.slots.len()],
        };
        for (i, row) in plan.slots.iter().enumerate() {
            let value = match (&model.router, plan.router) {
                (Some(router), Some(slot)) if slot.0 as usize == i => router
                    .initial(None, "/")
                    .map_err(|e| format!("slot {i}: {e:?}"))?,
                _ => {
                    model
                        .eval(plan.code(row.init), &model.slots, &[])
                        .map_err(|trap| format!("slot {i}: {trap}"))?
                        .value
                }
            };
            model.slots[i] = value;
        }
        Ok(model)
    }

    /// The slots after `action` on a text input, or what its turn is refused by, in the
    /// order a commit meets them: the action's own trap, a write its slot's type refuses,
    /// the location table's refusal of the router it would commit (its last assignment),
    /// else the first shown derive's trap on the written slots.
    pub fn act(&self, action: ActionsId, text: &str) -> Result<Vec<Value>, Refusal> {
        let body = self.plan.code(self.plan.action(action).body);
        let outcome = self
            .eval(body, &self.slots, &[Value::str(text)])
            .map_err(Refusal::Trap)?;
        let mut next = self.slots.clone();
        let mut routed = None;
        for (slot, value) in outcome.writes {
            let row = &self.plan.slots[slot as usize];
            if !value.typed(self.plan, row.ty) {
                return Err(Refusal::SlotType(self.plan.str(row.name).into()));
            }
            if self.plan.router.is_some_and(|router| router.0 == slot) {
                routed = Some(slot as usize);
            }
            next[slot as usize] = value;
        }
        if routed.is_some_and(|slot| !self.located(&next[slot])) {
            return Err(Refusal::Location);
        }
        for row in self.plan.derives.iter() {
            self.eval(self.plan.code(row.body), &next, &[])
                .map_err(|trap| {
                    Refusal::Trap(format!("derive `{}`: {trap}", self.plan.str(row.name)))
                })?;
        }
        Ok(next)
    }

    /// Whether the location table admits a router's top visit, as the current engine's
    /// router asks it at each commit of a changed router.
    fn located(&self, value: &Value) -> bool {
        let router = self.router.as_deref().and_then(|r| r.read(value));
        router
            .as_ref()
            .and_then(exact_route::top)
            .is_some_and(|top| {
                exact_engine_host::canonical_url(self.plan, Some(&top.location())).is_ok()
            })
    }

    pub fn commit(&mut self, slots: Vec<Value>) {
        self.slots = slots;
    }
}

/// A trap's byte, read from its printed form: every trap of either VM carries one.
fn pc_of(printed: &str) -> usize {
    let digits = printed.split("pc: ").nth(1).unwrap_or("");
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse().unwrap_or(usize::MAX)
}

/// The core's refusal of a boot, in the model's words: the slot, its initializer's trap
/// and the function at the trap's byte.
pub fn boot_refused(plan: &Plan, detail: &str) -> String {
    let slot = detail.strip_prefix("slot ").and_then(|rest| {
        let index: usize = rest.split(':').next()?.parse().ok()?;
        plan.slots.get(index)
    });
    match slot {
        Some(row) => format!(
            "{detail} in {}",
            function_at(plan.code(row.init), pc_of(detail))
        ),
        None => detail.into(),
    }
}

/// The core's refusal of a turn, in the model's words: a trap with the function at its
/// byte, a shown derive's named; the slot whose type refused a write; the route link's
/// refusal of the router; else the refusal as printed.
pub fn refused(plan: &Plan, refusal: &exact_core_engine::ActionRefusal) -> Refusal {
    use exact_core_plan::{ActionError, ReadSite, Trap};
    match (&refusal.error, refusal.action) {
        (
            ActionError::Trap(Trap::Reader {
                site: ReadSite::Derive(id),
                cause,
            }),
            _,
        ) => {
            let row = plan.derive(*id);
            let trap = printed(plan.code(row.body), cause);
            Refusal::Trap(format!("derive `{}`: {trap}", plan.str(row.name)))
        }
        (ActionError::Trap(trap), Some(action)) => {
            Refusal::Trap(printed(plan.code(plan.action(action).body), trap))
        }
        (ActionError::SlotType { slot }, _) => Refusal::SlotType(slot.clone()),
        (ActionError::RouterRefused, _) => Refusal::Location,
        (other, _) => Refusal::Other(format!("{other:?}")),
    }
}

#[test]
fn appending_and_prepending_charge_the_current_evaluators_list_steps() {
    let plan = contract::compile(
        "component App\n  state rows: number[] = []\n  action append\n    rows = rows.concat([-1])\n  action prepend\n    rows = [-1].concat(rows)\n  view\n    text \"rows\"\n",
    ).unwrap();
    let mut model = Model::boot(&plan).unwrap();
    for n in [100, 10_000, 65_535, 65_536, 1_000_000] {
        model.commit(vec![Value::list(vec![Value::Number(0.); n])]);
        for (action, index) in [(ActionsId(0), n), (ActionsId(1), 0)] {
            match model.act(action, "") {
                Ok(slots) => {
                    assert!(n < 65_536);
                    let Value::List(rows) = &slots[0] else {
                        panic!("list write")
                    };
                    assert_eq!(rows.len(), n + 1);
                    assert_eq!(rows[index], Value::Number(-1.));
                }
                Err(Refusal::Trap(trap)) => {
                    assert!(
                        n >= 65_536 && trap.contains("IterationLimit") && trap.contains("concat"),
                        "{n}: {trap}"
                    );
                }
                Err(other) => panic!("{other:?}"),
            }
        }
    }
}
