//! Full presents of individual fixture callbacks on independent identical worlds.
use crate::garden::{growth_peak, start_drawn_ticks, Picture};
use crate::{Stopwatch, Timed};
use exact_game_core::*;
use exact_game_plant_life::balance::{seconds, CROPS, KINDS};
#[cfg(debug_assertions)]
use exact_game_plant_life::Schedule;
use exact_game_plant_life::{picture, present, published, Args, Census, Drawn};
use std::time::Instant;

struct Part<const PART: u8>;
impl<const PART: u8> Game for Part<PART> {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
    }
    fn present(w: &Read, p: &mut Present, s: &Settings) {
        match PART {
            0 => Drawn::present(w, p, s),
            1 => present::garden(w, p),
            2 => picture::present(w, p),
            3 => published::present(w, p),
            _ => unreachable!(),
        }
    }
}
fn sample<const PART: u8>(n: u32, samples: usize) {
    let (due, _) = growth_peak(n);
    let fruit_born: u32 = CROPS
        .iter()
        .enumerate()
        .filter(|(_, crop)| seconds(u64::from(crop.grow_s)) == due)
        .map(|(kind, crop)| {
            (n / KINDS as u32 + u32::from((kind as u32) < n % KINDS as u32)) * u32::from(crop.slots)
        })
        .sum();
    let mut ticks = Vec::new();
    let mut games = Vec::new();
    let mut presents = Vec::new();
    for i in 0..samples + 2 {
        let mut sim = start_drawn_ticks::<Timed<Part<PART>>>(n, due - 65, Picture::Stepped);
        sim.present(&Settings::default());
        for _ in 0..64 {
            sim.step(1);
            sim.present(&Settings::default());
        }
        assert_eq!(sim.tick().0, due);
        let fruit = sim.world().resource::<Census>().fruit;
        #[cfg(debug_assertions)]
        let directory = sim.world().resource::<Schedule>().queue.directory_work();
        #[cfg(debug_assertions)]
        directory.reset();
        sim.reset_counters();
        let start = Instant::now();
        sim.step(1);
        let tick = start.elapsed().as_nanos() as u64;
        assert_eq!(sim.world().resource::<Census>().fruit - fruit, fruit_born);
        if i == 2 && cfg!(debug_assertions) {
            let c = sim.counters();
            println!("part:{PART}:tick rows={} marks={} pages={} copied={} allocated={} propagated={} holds={} layouts={}", c.rows_written(), c.rows_marked(), c.pages_prepared(), c.pages_copied(), c.pages_allocated(), c.rows_propagated(), c.holds_taken(), c.row_layout_reads());
            #[cfg(debug_assertions)]
            {
                let c = directory.counters();
                println!(
                    "part:{PART}:schedule visits={} copied={} allocated={} rows={}",
                    c.paged_spine(),
                    c.pages_copied(),
                    c.pages_allocated(),
                    c.rows_written()
                );
            }
        }
        sim.reset_counters();
        let start = Instant::now();
        let report = sim.present(&Settings::default());
        let present = start.elapsed().as_nanos() as u64;
        if i == 2 && cfg!(debug_assertions) {
            println!("part:{PART}:present {report:?} {:?}", sim.present_work());
            println!(
                "part:{PART}:declarations {}",
                sim.counters().look_rows_written()
            );
        }
        let game = sim.edit(|w| w.capability::<Stopwatch>().last);
        if i >= 2 {
            ticks.push(tick);
            games.push(game);
            presents.push(present);
        }
    }
    crate::drive::line(&format!("part:{PART}:step"), ticks);
    crate::drive::line(&format!("part:{PART}:game"), games);
    crate::drive::line(&format!("part:{PART}:present"), presents);
}
/// Each part includes the engine's selection, staging, judgment, publication and retirement.
/// Part zero uses the complete fixture callback, one the logical garden, two its picture and
/// three its publications. Each present timer includes both the callback and the engine work.
pub fn run(n: u32, samples: usize) {
    assert!(samples > 0, "read at least one sample");
    sample::<0>(n, samples);
    sample::<1>(n, samples);
    sample::<2>(n, samples);
    sample::<3>(n, samples);
}
