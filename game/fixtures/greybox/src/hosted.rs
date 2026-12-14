use crate::{bindings, host::producers, look::BEACONS, Args, Greybox, IDENTITY, SEED};
use exact_game_hosted::{
    exact_game_host::{Made, Refusal, WallTime},
    DeviceEvent, Field, HostedWorld,
};
use exact_game_session::{core::data, Origin, Renderer, Session};

/// A silent Grey Box [`HostedWorld`] ready for optional hooks before `into_made`.
pub fn hosted(args: Args) -> Result<HostedWorld, Refusal> {
    hosted_with_bundle(args, None)
}

/// Construct a hosted Grey Box [`HostedWorld`] with an optional baked shader bundle.
pub fn hosted_with_bundle(args: Args, bundle: Option<&[u8]>) -> Result<HostedWorld, Refusal> {
    hosted_with_bundle_for(
        args,
        bundle,
        exact_gpu_device::Capabilities::default(),
        false,
    )
}

/// Construct a hosted Grey Box [`HostedWorld`] with explicit target capabilities
/// and optional eager pipeline materialization for offline shader baking (LLP 1225.000 D2).
pub fn hosted_with_bundle_for(
    args: Args,
    bundle: Option<&[u8]>,
    capabilities: exact_gpu_device::Capabilities,
    eager_pipelines: bool,
) -> Result<HostedWorld, Refusal> {
    let mut session = Session::new(0, 0);
    if bundle.is_some() {
        session.record_shader_selections().map_err(Refusal)?;
    }
    session
        .make_with(
            || {
                Ok(Origin::of::<Greybox>(
                    IDENTITY,
                    data::encode(&args),
                    SEED,
                    producers,
                ))
            },
            move |generation, lifetime| {
                let mut renderer = Renderer::for_post(capabilities, generation, lifetime);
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
    Ok(HostedWorld::new(session, bundle.map(<[u8]>::to_vec))?.with_fields([Field::of(BEACONS)]))
}

/// A silent Grey Box on a host-owned surface, with its beacon publication.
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
        .map_err(|why| Refusal(format!("supply a Grey Box argument object: {why}")))?;
    let mut args = Args::default();
    for (name, value) in fields {
        let wrong = || {
            Refusal(format!(
                "invalid Grey Box argument {name}; use its declared name and type"
            ))
        };
        match name.as_str() {
            "paused" => args.paused = value.as_bool().ok_or_else(wrong)?,
            "more" => {
                args.more = value
                    .as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .ok_or_else(wrong)?
            }
            _ => return Err(wrong()),
        }
    }
    hosted_with_bundle(args, bundle)
}

/// The generated Apple world table supplies the baked bundle and live capabilities.
#[cfg(target_vendor = "apple")]
pub fn apple_world(
    _args: &str,
    kept: Option<&[u8]>,
    at: WallTime,
    sides: exact_apple_world::Sides,
) -> Result<Made<exact_apple_world::AppleDeviceEvent>, Refusal> {
    let hosted = hosted_with_bundle_for(Args::default(), sides.shaders, sides.capabilities, false)?;
    exact_apple_world::RenderedWorld::from_hosted(hosted, sides, kept, at)
}
