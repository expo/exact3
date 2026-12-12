// Legacy fixtures omit owner-qualified names for a lone paged map.
include!("../../../src/schema/page.rs");

fn main() {
    let page = render_page::<Drift>(exact_game_drift::SEED, Args::shape(), true);
    println!("{}", page.unwrap_or_else(|refused| panic!("{refused}")));
}
