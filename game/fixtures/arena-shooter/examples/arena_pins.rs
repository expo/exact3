#[path = "../tests/support/mod.rs"]
mod support;

fn main() {
    let table = support::histories::histories(|_| {});
    assert_eq!(table, support::pins::TABLE);
    for value in table {
        println!("{value:016x}");
    }
}
