#[cfg(exact_native)]
mod field_observation;

fn main() {
    #[cfg(exact_native)]
    field_observation::run::<false>();
}
