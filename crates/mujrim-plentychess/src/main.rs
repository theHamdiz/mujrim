#![doc = env!("CARGO_PKG_DESCRIPTION")]

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    adapter::cpu_variant::hand_over(&arguments);
    adapter::run::<mujrim_plentychess::PlentyChess>(&arguments);
}
