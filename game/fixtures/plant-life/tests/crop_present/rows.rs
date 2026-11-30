//! Each published key and its value after the peak tick in a fourteen-plant garden.
use exact_game_3d::{Environment, Fill, ModelLook, Solid, Sun};
use exact_game_audio::Voice;
use exact_game_core::{data::fnv1a, LookChange, Looks, Owner};
use exact_game_plant_life::{
    BagRow, Clock, FruitLook, GardenerLook, PlantLook, PlotHud, ShopRow, Status, Timers,
};
use exact_game_render_core::Place;

fn value(looks: &Looks, row: &LookChange<'_>, stale_before: Option<&Looks>) -> String {
    if let Some((current, None)) = row.value::<PlantLook>() {
        if let Some((_, Some(previous))) =
            stale_before.and_then(|old| old.row::<PlantLook>(row.owner()))
        {
            return format!("{:?}", (current, Some(previous)));
        }
    }
    macro_rules! typed {
        ($($ty:ty),*) => {$(
            if let Some(values) = row.value::<$ty>() {
                return format!("{values:?}");
            }
        )*};
    }
    typed!(
        PlantLook,
        FruitLook,
        GardenerLook,
        PlotHud,
        BagRow,
        Status,
        Timers,
        ShopRow,
        Clock,
        Place,
        ModelLook,
        Solid,
        Sun,
        Environment,
        Fill,
        Voice
    );
    if let Owner::Instance {
        scope: (u32::MAX, u32::MAX),
        key,
    } = row.owner()
    {
        for p in looks.publications() {
            if key.get(4..) == Some(p.name().as_bytes()) {
                return format!("{p:?}");
            }
        }
    }
    panic!("unrecognized growth row {:?} {}", row.owner(), row.look());
}

pub(super) fn fingerprints(looks: &Looks, stale_before: Option<&Looks>) -> Vec<String> {
    assert!(looks.starts_over(0));
    looks
        .changes(0)
        .map(|row| {
            let key = format!("{:?} {}", row.owner(), row.look());
            format!(
                "{:016x}{:016x}",
                fnv1a(key.as_bytes()),
                fnv1a(value(looks, &row, stale_before).as_bytes())
            )
        })
        .collect()
}
