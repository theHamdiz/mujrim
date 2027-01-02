fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = tuner::run::<mujrim_reckless::tune::Opponent>(&arguments) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
