//! `unbridled` CLI entrypoint — interactive `exact-terminal` TUI or headless `-p` mode.

use crate::agent::{run_agent_turn, EventBus, TurnContext};
use crate::config::{default_config_dir, Effort, Keys, Settings};
use crate::ibex_tool::StateStore;
use crate::openrouter::OpenRouterClient;
use crate::session::{SessionStats, TranscriptStore};
use crate::{terminal_links, Options, UnbridledData};
use exact_terminal::Mode;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/terminal.plan"));

fn print_help() {
    println!(
        "unbridled — minimal coding-agent harness on exact-terminal\n\
\n\
USAGE:\n\
  unbridled [OPTIONS]\n\
\n\
OPTIONS:\n\
  -f, --fullscreen        Run in alternate-screen fullscreen mode (default: inline scrollback)\n\
  -m, --model <SLUG>      OpenRouter model slug (e.g. openrouter/auto)\n\
  -e, --effort <LEVEL>    Reasoning effort: none | minimal | low | medium | high | xhigh\n\
  -g, --goal <TEXT>       Set an initial persistent session goal\n\
  -p, --prompt <TEXT>     Headless one-shot mode (prints final reply to stdout)\n\
  -C, --cwd <DIR>         Working directory for bash tool\n\
  -h, --help              Show this help"
    );
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut fullscreen = false;
    let mut model_override: Option<String> = None;
    let mut effort_override: Option<Effort> = None;
    let mut goal = String::new();
    let mut headless_prompt: Option<String> = None;
    let mut cwd: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "-f" | "--fullscreen" => fullscreen = true,
            "-m" | "--model" => {
                model_override = Some(args.next().ok_or("--model requires a value")?);
            }
            "-e" | "--effort" => {
                let raw = args.next().ok_or("--effort requires a value")?;
                effort_override =
                    Some(Effort::parse(&raw).ok_or_else(|| format!("invalid --effort `{raw}`"))?);
            }
            "-g" | "--goal" => {
                goal = args.next().ok_or("--goal requires a value")?;
            }
            "-p" | "--prompt" => {
                headless_prompt = Some(args.next().ok_or("--prompt requires a value")?);
            }
            "-C" | "--cwd" => {
                cwd = Some(PathBuf::from(args.next().ok_or("--cwd requires a value")?));
            }
            other => {
                return Err(format!("unknown argument `{other}` (use --help)").into());
            }
        }
    }

    let workdir = match cwd {
        Some(p) => p,
        None => std::env::current_dir()?,
    };

    // Headless one-shot mode (`unbridled -p "..."`)
    if let Some(prompt) = headless_prompt {
        let config_dir = default_config_dir();
        let mut settings = Settings::load(config_dir.as_deref());
        if let Some(m) = model_override {
            settings.model = m;
        }
        if let Some(ef) = effort_override {
            settings.effort = ef.as_str().to_string();
        }
        let keys = Keys::load(config_dir.clone(), true);
        let api_key = keys
            .openrouter()
            .ok_or("OPENROUTER_API_KEY not set (run interactive `unbridled` and `/settings`, or export OPENROUTER_API_KEY)")?
            .to_string();
        let mut store = TranscriptStore::new(config_dir.as_deref());
        let state_store = StateStore::new(store.session_dir());
        store.push_user(&prompt);
        let _ = store.save();

        let ctx = TurnContext {
            backend: Arc::new(OpenRouterClient::default()),
            api_key,
            model: settings.model.clone(),
            model_prompt_price: 0.0,
            model_completion_price: 0.0,
            effort: settings.effort_enum(),
            cwd: workdir,
            settings,
            goal,
            transcript: Arc::new(Mutex::new(store)),
            state_store: Arc::new(Mutex::new(state_store)),
            interactive: false,
            stats: SessionStats::default(),
            cancel: Arc::new(AtomicBool::new(false)),
            next_entry_id: Arc::new(Mutex::new(0)),
            queued_user_messages: Arc::new(Mutex::new(Default::default())),
            bus: EventBus::default(),
        };
        let reply = run_agent_turn(ctx)?;
        println!("{reply}");
        return Ok(());
    }

    let mode = if fullscreen {
        Mode::Fullscreen
    } else {
        Mode::Inline
    };
    let plan = exact_plan::Plan::decode_terminal(PLAN_BYTES)
        .map_err(|err| format!("decode terminal.plan: {err:?}"))?;

    #[cfg(unix)]
    let (cols, rows) = {
        let sz = exact_terminal::term::TerminalSize::query();
        (sz.cols, sz.rows)
    };
    #[cfg(not(unix))]
    let (cols, rows) = (100, 30);

    let opts = Options {
        cwd: workdir,
        model_override,
        effort_override,
        goal,
        ..Options::default()
    };
    let mut host = terminal_links::boot(plan, "/", UnbridledData::new(opts), (), mode, cols, rows)?;

    #[cfg(unix)]
    exact_terminal::term::run_interactive(&mut host)?;
    Ok(())
}
