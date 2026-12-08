//! Interactive Drift ([`interactive::Drift`]) on a host-owned surface.
use super::*;
use exact_game_hosted::{
    exact_game_host::{Made, Refusal, WallTime},
    DeviceEvent, HostedWorld,
};
use exact_game_session::{Origin, Session};

pub fn hosted(args: Args) -> Result<HostedWorld, Refusal> {
    hosted_with_bundle(args, None)
}

/// Construct a hosted Drift [`HostedWorld`] with an optional baked shader
/// bundle so callers can attach observers or hooks before [`HostedWorld::into_made`].
pub fn hosted_with_bundle(args: Args, bundle: Option<&[u8]>) -> Result<HostedWorld, Refusal> {
    hosted_with_bundle_for(
        args,
        bundle,
        exact_gpu_device::Capabilities::default(),
        false,
    )
}

/// Construct a hosted Drift [`HostedWorld`] with explicit target capabilities
/// and optional eager pipeline materialization for offline shader baking (LLP 1225.000 D2).
pub fn hosted_with_bundle_for(
    args: Args,
    bundle: Option<&[u8]>,
    capabilities: exact_gpu_device::Capabilities,
    eager_pipelines: bool,
) -> Result<HostedWorld, Refusal> {
    if args.seeded != Seeded::None {
        return Err(Refusal(
            "hosted Drift omits seeded mutations; pass Seeded::None".into(),
        ));
    }
    if (args.movers != 0 && args.movers != 2)
        || args.clustered
        || args.drifters != 3
        || args.extra_roll != 0
    {
        return Err(Refusal(
            "hosted Drift supports default movers (0 or 2) and bodies count".into(),
        ));
    }
    let interactive = interactive::Args {
        bodies: args.bodies,
        rest: args.movers == 0,
        panic_at: 0,
    };
    let mut session = Session::new(0, 0);
    if bundle.is_some() {
        session.record_shader_selections().map_err(Refusal)?;
    }
    session
        .make_with(
            || {
                Ok(Origin::of::<interactive::Drift>(
                    interactive::IDENTITY,
                    exact_game_core::data::encode(&interactive),
                    SEED,
                    interactive::producers,
                ))
            },
            move |generation, lifetime| {
                let mut renderer =
                    exact_game_session::Renderer::new(capabilities, generation, lifetime);
                if eager_pipelines {
                    renderer.materialize_pipelines();
                }
                renderer
            },
        )
        .map_err(|why| Refusal(why.to_string()))?;
    session
        .devices(bindings())
        .map_err(|why| Refusal(why.to_string()))?;
    HostedWorld::new(session, bundle.map(<[u8]>::to_vec))
}

pub fn make_hosted(
    args: &str,
    kept: Option<&[u8]>,
    now: WallTime,
) -> Result<Made<DeviceEvent>, Refusal> {
    make_hosted_with_bundle(args, kept, now, None)
}

/// Construct for an executor that registers the game's baked shader bundle.
pub fn make_hosted_with_bundle(
    args: &str,
    kept: Option<&[u8]>,
    now: WallTime,
    bundle: Option<&[u8]>,
) -> Result<Made<DeviceEvent>, Refusal> {
    hosted_from_args(args, bundle)?.into_made(kept, now)
}

/// The world a launch's argument object names, before `into_made`, so a host
/// can install its hooks first.
/// Platform-neutral hosted world entry point (LLP 1225.001 D1).
pub fn hosted_world(args: &str, bundle: Option<&[u8]>) -> Result<HostedWorld, Refusal> {
    hosted_from_args(args, bundle)
}

pub fn hosted_from_args(args: &str, bundle: Option<&[u8]>) -> Result<HostedWorld, Refusal> {
    let fields = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(args)
        .map_err(|why| Refusal(format!("supply a Drift argument object: {why}")))?;
    let mut args = Args::default();
    for (name, value) in fields {
        let wrong = || {
            Refusal(format!(
                "invalid Drift argument {name}; use its declared name and type"
            ))
        };
        let int = || {
            value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(wrong)
        };
        match name.as_str() {
            "bodies" => args.bodies = int()?,
            "rest" => {
                args.movers = if value.as_bool().ok_or_else(wrong)? {
                    0
                } else {
                    2
                }
            }
            "movers" => {
                let movers = int()?;
                if movers != 0 && movers != 2 {
                    return Err(wrong());
                }
                args.movers = movers;
            }
            _ => return Err(wrong()),
        }
    }
    hosted_with_bundle(args, bundle)
}
