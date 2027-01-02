fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    adapter::cpu_variant::hand_over(&arguments);
    if let Some(("learn", rest)) = arguments
        .split_first()
        .map(|(first, rest)| (first.as_str(), rest))
    {
        if let Err(error) = mujrim_ateed::likeness::command(rest) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    adapter::run::<mujrim_ateed::Ateed>(&arguments);
}
