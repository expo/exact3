//! Window setters publish at the same commit point as retained pin boundaries.
use crate::{
    active::events::replace_once as hook, census::Census, mode, plan::Plan, resource::quote,
};
use exact_core_engine::DevStyleSnapshot;
use exact_plan::{
    EventKind, HandlersId,
    Opcode::{Command, Return, Str},
    StrId,
};
use exact_plan_kernel_helpers::bridge;

pub(crate) fn enabled(plan: &Plan) -> bool {
    crate::commands::selected(plan).window
}

pub(crate) fn argument(plan: &Plan) -> &'static str {
    select(enabled(plan), "mode")
}

pub(crate) fn initial(plan: &Plan, runner: &DevStyleSnapshot) -> String {
    if !enabled(plan) {
        return String::new();
    }
    let modes = runner.modes();
    let words = modes.iter().map(|(axis, value)| format!("{axis}={value}"));
    words.collect::<Vec<_>>().join(" ")
}

pub(crate) fn attribute(words: &str) -> String {
    if words.is_empty() {
        return String::new();
    }
    format!(" data-exact-mode=\"{}\"", crate::projection::escape(words))
}

// A pin on the only axis covers the entire window tuple.
pub(crate) fn floating_pins(plan: &Plan) -> bool {
    enabled(plan) && plan.axes.len() > 1
}

fn late_effects(plan: &Plan) -> bool {
    plan.router.is_some()
        || !plan.resources.is_empty()
        || !plan.mutations.is_empty()
        || !plan.timers.is_empty()
        || crate::commands::enabled(plan)
}

pub(crate) fn managed_pins(plan: &Plan) -> bool {
    *plan.facts.window_pins.get_or_init(|| {
        floating_pins(plan)
            || enabled(plan)
                && mode::changing(plan)
                && (late_effects(plan)
                    || plan.handlers.iter().any(|handler| {
                        let ops = crate::active::walk(plan, vec![plan.action(handler.action).body]);
                        ops.iter().any(|op| op.op == exact_plan::Opcode::StoreSlot)
                            && ops.iter().any(|op| op.op == Command)
                    }))
    })
}

// A single root write with no later effects needs only its own undo word.
fn final_write(plan: &Plan) -> bool {
    plan.axes.len() == 1 && !plan.facts.development && !late_effects(plan) && !managed_pins(plan)
}

pub(crate) fn varies<T>(plan: &Plan, pins: &[T]) -> bool {
    enabled(plan) && (pins.is_empty() || floating_pins(plan))
}

pub(crate) fn setter(plan: &Plan, axis: &str, value: &str) -> String {
    let text = |js| serde_json::from_str::<String>(js).ok();
    if let Some(tuple) = text(axis)
        .zip(text(value))
        .and_then(|(a, v)| literal_tuple(plan, &a, &v))
    {
        let word = quote(&mode::words(plan, tuple).join(" "));
        return if final_write(plan) {
            format!("mode.word={word};")
        } else {
            format!("mode.word=[{word}];")
        };
    }
    plan.facts.dynamic_setter.set(true);
    format!("setMode(mode,{axis},{value});")
}

fn literal_tuple(plan: &Plan, axis: &str, value: &str) -> Option<u32> {
    (plan.axes.len() == 1)
        .then(|| exact_plan_kernel_helpers::bridge::window_with(plan, 0, &[(axis, value)]))
        .flatten()
}

fn select(yes: bool, js: &str) -> &str {
    if yes {
        js
    } else {
        ""
    }
}

pub(crate) fn runtime(plan: &Plan, initial: &str, census: &Census, pins: bool) -> String {
    if !enabled(plan) {
        return String::new();
    }
    let validate = plan.facts.dynamic_setter.get();
    let floating = pins && floating_pins(plan);
    let final_write = final_write(plan);
    let fragment = census.fragment.is_some();
    let mut js = String::new();
    if validate || floating || fragment {
        let words = (0..bridge::tuples(plan))
            .map(|id| quote(&mode::words(plan, id).join(" ")))
            .collect::<Vec<_>>()
            .join(",");
        js.push_str(&format!("const modeWords=[{words}];"));
    }
    if fragment {
        let initial = quote(initial);
        js.push_str(&format!(
            "if(!modeWords.includes(r.dataset.exactMode))r.dataset.exactMode={initial};"
        ));
    }
    js.push_str(select(
        !final_write,
        "let modeTuple=r.dataset.exactMode,modeTurn;",
    ));
    if validate {
        let message = "console.warn('setMode requires a declared axis and value:',axis,value);";
        let warn = select(census.development, message);
        let check = if final_write {
            "if(modeWords.includes(word)){mode.word=word;return;}"
        } else {
            "const base=modeTuple.split(' '),i=base.findIndex(word=>word.startsWith(axis+'='));if(i>=0){base[i]=word;if(modeWords.includes(base.join(' '))){(mode.word??=[])[i]=word;return;}}"
        };
        js.push_str(&format!("function setMode(mode,axis,value){{if(typeof axis==='string'&&typeof value==='string'){{const word=axis+'='+value;{check}}}{warn}}}"));
    }
    if final_write {
        return js + "function writeMode(word){if(r.dataset.exactMode!==word)r.setAttribute('data-exact-mode',word);}";
    }
    js.push_str("const overlayMode=(tuple,words)=>tuple.split(' ').map((word,i)=>words[i]??word).join(' ');");
    if pins {
        js.push_str(if floating { "const pinWord=(table,tuple)=>modeWords[table[tuple]],tupleIndex=word=>modeWords.indexOf(word);" } else { "const pinWord=word=>word,tupleIndex=()=>0;" });
        js.push_str(include_str!("window-pins.js"));
    }
    let pin_writes = select(pins, "paintPins(changed?modePins.keys():dirty,word);");
    let keep = "if(p.present&&mode.present)p.present=mode.present;";
    let latest = select(census.development, keep);
    let present = select(census.development, "mode.present?.(committed);");
    js + &format!("function writeMode(word,dirty){{const changed=modeTuple!==word;modeTuple=word;if(changed&&r.dataset.exactMode!==word)r.setAttribute('data-exact-mode',word);{pin_writes}}}
function publishMode(mode){{if(mode.word)mode.undo=modeTuple;writeMode(mode.word?overlayMode(modeTuple,mode.word):modeTuple,mode.dirty);}}
function acceptMode(mode){{
  let committed=modeTuple;
  for(let p=mode.parent;p;p=p.parent){{
    for(const [i,value]of mode.edits)if(!mode.innerWrites?.has(i)){{p.saved[i]=value;(p.innerWrites??=new Set()).add(i);}}
    {latest}
    if(p.undo===undefined)continue;
    if(mode.word){{p.undo=overlayMode(p.undo,mode.word);p.word=p.word.map((word,i)=>mode.word[i]??word);}}
    committed=p.undo;
  }}
  modeTurn=mode.parent;{present}
}}")
}

pub(crate) fn turn(plan: &Plan, mut source: String, pins: bool) -> Result<String, String> {
    let repair =
        "if(mode.dirty||mode.innerWrites&&mode.edits.length){prepared=view();commitView();}";
    let repair = select(!crate::resource::sources::platforms(plan), repair);
    let prune = select(pins, "prunePins(mode);");
    let refuse = format!("{repair}}}finally{{modeTurn=mode.parent;{prune}if(mode.undo!==undefined||mode.dirty)writeMode(mode.undo??modeTuple,mode.dirty);}}");
    let local = final_write(plan);
    let begin = "const mode={parent:modeTurn,saved:saved.slots};modeTurn=mode;";
    let publish = "if(mode.word){undo=r.dataset.exactMode;writeMode(mode.word);}";
    let body = "body(mode);mode.edits=edits;";
    for (anchor, compact, full) in [
        ("/*mode.begin*/", "const mode={};let undo;", begin),
        ("/*mode.body*/", "body(mode);", body),
        ("/*mode.publish*/", publish, "publishMode(mode);"),
        ("/*mode.accept*/", "", "acceptMode(mode);"),
        ("/*mode.restore*/", "", "try{"),
        ("/*mode.refuse*/", "if(undo)writeMode(undo);", &refuse),
    ] {
        let code = if local { compact } else { full };
        if enabled(plan) {
            source = hook(&source, anchor, code)?;
        } else {
            let default = select(anchor == "/*mode.body*/", "body();");
            source = source.replace(anchor, default);
        }
    }
    Ok(source)
}

/// A press with only one whole-tuple assignment needs no view transaction.
pub(crate) fn bare(plan: &Plan) -> Option<u32> {
    if plan.axes.len() != 1
        || plan.router.is_some()
        || plan.handlers.len() != 1
        || !plan.regions.is_empty()
        || crate::resource::ordinary_live(plan)
        || plan.bindings.iter().any(|b| mode::pin(&b))
    {
        return None;
    }
    let h = plan.handler(HandlersId(0));
    if h.event != EventKind::Press || h.args.len != 0 {
        return None;
    }
    let target = plan.nodes.iter().find(|node| node.handlers.len == 1)?;
    if crate::projection::nodes::plan_element(plan, &target)
        .ok()?
        .0
        != "button"
    {
        return None;
    }
    let ops: Vec<_> = exact_plan::bytecode::instructions(plan.code(plan.action(h.action).body))
        .map(Result::unwrap)
        .filter(|i| i.op != Return)
        .map(|i| (i.op, i.args))
        .collect();
    let text = |id| plan.str(StrId(id as u32));
    match ops.as_slice() {
        [(Str, [axis, ..]), (Str, [value, ..]), (Command, [name, 2, ..])]
            if text(*name) == "setMode"
                && !mode::ink_reach(plan).ok()?.iter().any(|ink| ink.reads) =>
        {
            literal_tuple(plan, text(*axis), text(*value))
        }
        _ => None,
    }
}

pub(crate) fn bare_script(plan: &Plan, tuple: u32, initial: &str) -> String {
    let word = mode::words(plan, tuple).join(" ");
    if word == initial {
        return String::new();
    }
    if crate::control::admission::outside(plan) {
        return format!(
            r#"<script>{{let m;document.currentScript.previousSibling.addEventListener("click",()=>m||=document.body.dataset.exactMode={});addEventListener("pagehide",e=>m||=!e.persisted)}}</script>"#,
            quote(&word)
        );
    }
    format!(
        r#"<script>{{let m;const n=document.currentScript.previousSibling,r=document.body,press=()=>m||=r.dataset.exactMode={};n.addEventListener("click",press);addEventListener("pagehide",e=>m||=!e.persisted);{}}}</script>"#,
        quote(&word),
        crate::sanitize::escape_inline_script(&crate::control::drain_button("n", "press"))
    )
}
