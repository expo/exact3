//! The page's schema: arguments, input, the publications and messages a page reads
//! and sends, the actions it presses, and the names a delivery does not carry.
mod schema {
    use exact_game_core::Publication;
    use exact_game_plant_life::{
        self as exact_game_drift, drawn, host, published, Args, Command, Drawn as Drift, Note,
        AWAY, COMMAND, NOTE, PAGE,
    };
    include!("../../../web/fixture/examples/schema/body.rs");

    fn row<T: Data>(p: Publication<T>) -> String {
        let (name, value) = p.shape();
        format!("{name:?}:{}", shape_with_caps(&value, Some((256, 4096))))
    }

    pub fn print() {
        let rows = [
            row(published::STATUS),
            row(published::PLOT),
            row(published::TIMERS),
            row(published::CLOCK),
            row(published::SHOP),
            row(published::CATALOGUE),
            row(published::BACKPACK),
            row(published::SHOWING),
            row(published::STYLE),
        ];
        println!("export const publications = {{{}}};", rows.join(","));
        let commands = [
            row(Publication::<u64>::named(AWAY)),
            row(Publication::<Command>::named(COMMAND)),
            row(Publication::<u32>::named(PAGE)),
            row(Publication::<drawn::ViewStyle>::named(drawn::STYLE)),
        ];
        println!("export const messagesIn = {{{}}};", commands.join(","));
        let notes = row(Publication::<Note>::named(NOTE.name));
        println!("export const messagesOut = {{{notes}}};");
        println!(
            "export const bridgeWire = {};",
            shape(&Vec::<exact_game_web::HostRecord>::shape())
        );
        println!("export const actions = {:?};", host::ACTIONS);
        main();
    }
}
fn main() {
    schema::print();
}
