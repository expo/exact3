use exact_sync_api::Core;
use exact_sync_search::{search::search, world::Menu};

const PINS: &[(&str, usize, usize, usize)] = &[
    ("small", 7, 39_949, 206_427),
    ("lean", 6, 2_266, 13_237),
    ("altered", 6, 2_698, 14_182),
    ("unknown_reason", 8, 2_351, 18_121),
    ("unregistered", 6, 2_872, 17_232),
    ("copied", 6, 4_534, 21_842),
    ("tight", 6, 1_730, 10_553),
    ("third", 6, 2_266, 13_237),
    ("third_wide", 6, 2_709, 15_042),
    ("small", 9, 837_363, 4_397_507),
    ("lean", 9, 100_243, 641_020),
    ("altered", 9, 482_833, 2_474_607),
    ("unregistered", 9, 86_215, 656_668),
    ("copied", 9, 355_734, 2_008_428),
    ("tight", 9, 72_281, 470_389),
    ("third", 9, 100_723, 642_325),
    ("third_wide", 9, 159_045, 1_016_033),
    ("repeated_add_key", 10, 20_084, 163_773),
    ("small", 11, 19_666_864, 106_917_822),
];

pub fn fixed<C: Core>(name: &str, depth: usize) {
    let &(_, _, states, steps) = PINS
        .iter()
        .find(|&&(menu, at, _, _)| (menu, at) == (name, depth))
        .expect("the selected menu and depth have pinned counts");
    let outcome = search::<C>(&Menu::named(name), depth, None);
    println!("{outcome}");
    assert!(outcome.found.is_none(), "{outcome}");
    assert_eq!(outcome.depth, depth, "{outcome}");
    assert_eq!((outcome.states, outcome.steps), (states, steps), "{name}");
    if name == "third_wide" {
        let too_large = match depth {
            6 => [174, 0, 174],
            9 => [10_289, 291, 10_416],
            _ => unreachable!("third_wide refusal counts are pinned"),
        };
        assert_eq!(outcome.new_calls.too_large, too_large);
    }
}

macro_rules! fixed_menus {
    ($client:ty; $($(#[$attr:meta])* $test:ident: $menu:literal, $depth:literal;)*) => {
        $(
            #[test]
            $(#[$attr])*
            fn $test() {
                support::fixed::<$client>($menu, $depth);
            }
        )*
    };
}

pub(crate) use fixed_menus;
