//! Writes the slider attack table, laid out for PEXT or for magic multiplication
//! depending on the CPU the crate is built for.

use std::path::Path;

include!("src/magics.rs");

const BISHOP: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
const ROOK: [(i8, i8); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn attacks(square: usize, occupied: u64, directions: &[(i8, i8)]) -> u64 {
    let mut attacks = 0;
    for &(rank_step, file_step) in directions {
        let (mut rank, mut file) = ((square / 8) as i8, (square % 8) as i8);
        loop {
            rank += rank_step;
            file += file_step;
            if !(0..8).contains(&rank) || !(0..8).contains(&file) {
                break;
            }
            let bit = 1u64 << (rank * 8 + file);
            attacks |= bit;
            if occupied & bit != 0 {
                break;
            }
        }
    }
    attacks
}

/// Squares whose occupancy matters: the empty-board attacks without the edges.
fn mask(square: usize, directions: &[(i8, i8)]) -> u64 {
    let rank = 0xFFu64 << (square / 8 * 8);
    let file = 0x0101_0101_0101_0101u64 << (square % 8);
    let edges =
        ((0xFF | 0xFF << 56) & !rank) | ((0x0101_0101_0101_0101 | 0x8080_8080_8080_8080) & !file);
    attacks(square, 0, directions) & !edges
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/magics.rs");
    println!("cargo::rustc-check-cfg=cfg(pext)");
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    let pext = features.split(',').any(|feature| feature == "bmi2");
    if pext {
        println!("cargo::rustc-cfg=pext");
    }

    println!("cargo::rustc-check-cfg=cfg(rays)");
    let needed = ["avx512bw", "avx512vbmi", "avx512vbmi2"];
    if needed
        .iter()
        .all(|&name| features.split(',').any(|feature| feature == name))
    {
        println!("cargo::rustc-cfg=rays");
    }

    let mut table = Vec::<u64>::new();
    let mut entries = String::new();
    for (name, directions, magics) in [
        ("BISHOP", BISHOP, BISHOP_MAGICS),
        ("ROOK", ROOK, ROOK_MAGICS),
    ] {
        entries += &format!("static {name}: [Slider; 64] = [\n");
        for (square, magic) in magics.into_iter().enumerate() {
            let mask = mask(square, &directions);
            let bits = mask.count_ones();
            let offset = table.len();
            table.resize(offset + (1 << bits), 0);
            // Every subset of the mask, in PEXT order.
            let (mut occupied, mut subset) = (0u64, 0usize);
            loop {
                let index = if pext {
                    subset
                } else {
                    (occupied.wrapping_mul(magic) >> (64 - bits)) as usize
                };
                let entry = &mut table[offset + index];
                let reached = attacks(square, occupied, &directions);
                assert!(
                    *entry == 0 || *entry == reached,
                    "magic {magic:#x} fails on square {square}"
                );
                *entry = reached;
                occupied = occupied.wrapping_sub(mask) & mask;
                subset += 1;
                if occupied == 0 {
                    break;
                }
            }
            let shift = 64 - bits;
            entries += &format!(
                "    Slider {{ mask: {mask:#x}, magic: {magic:#x}, offset: {offset}, shift: {shift} }},\n"
            );
        }
        entries += "];\n";
    }
    entries += &format!("static ATTACKS: [u64; {}] = [\n", table.len());
    for value in table {
        entries += &format!("{value:#x},");
    }
    entries += "];\n";
    let output = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    std::fs::write(Path::new(&output).join("sliders.rs"), entries).expect("the table is written");
}
