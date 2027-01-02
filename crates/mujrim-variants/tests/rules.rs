//! Counts of legal games that others have published, and the ends of each variant.

use position::Color;
use variants::{Ending, Game, Variant, Verdict, chess960_start, start_of};

fn counts(variant: Variant, fen: &str, wanted: &[u64]) {
    let game = Game::from_fen(variant, fen).unwrap();
    for (depth, &wanted) in (1..).zip(wanted) {
        assert_eq!(game.perft(depth), wanted, "{variant}, {fen}, depth {depth}");
    }
}

#[test]
fn starts_have_the_known_numbers_of_games() {
    for (variant, wanted) in [
        (Variant::Standard, [20, 400, 8_902, 197_281]),
        (Variant::Crazyhouse, [20, 400, 8_902, 197_281]),
        (Variant::KingOfTheHill, [20, 400, 8_902, 197_281]),
        (Variant::ThreeCheck, [20, 400, 8_902, 197_281]),
        (Variant::Antichess, [20, 400, 8_067, 153_299]),
        (Variant::Atomic, [20, 400, 8_902, 197_326]),
        (Variant::Horde, [8, 128, 1_274, 23_310]),
        (Variant::RacingKings, [21, 421, 11_264, 296_242]),
    ] {
        counts(variant, start_of(variant), &wanted);
    }
}

#[test]
fn harder_positions_have_the_known_numbers_of_games() {
    for (variant, fen, wanted) in [
        (
            Variant::Standard,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            &[48, 2_039, 97_862][..],
        ),
        (
            Variant::Standard,
            "bqnb1rkr/pp3ppp/3ppn2/2p5/5P2/P2P4/NPP1P1PP/BQ1BNRKR w HFhf - 2 9",
            &[21, 528, 12_189, 326_672],
        ),
        (
            Variant::Crazyhouse,
            "2k5/8/8/8/8/8/8/4K3[QRBNPqrbnp] w - - 0 1",
            &[301, 75_353],
        ),
        (
            Variant::Crazyhouse,
            "2k5/8/8/8/8/8/8/4K3[Qn] w - - 0 1",
            &[67, 3_083, 88_634],
        ),
        (
            Variant::Crazyhouse,
            "r1bqk2r/pppp1ppp/2n1p3/4P3/1b1Pn3/2NB1N2/PPP2PPP/R1BQK2R[] b KQkq - 0 1",
            &[42, 1_347, 58_057],
        ),
        (
            Variant::Atomic,
            "rn2kb1r/1pp1p2p/p2q1pp1/3P4/2P3b1/4PN2/PP3PPP/R2QKB1R b KQkq - 0 1",
            &[40, 1_238, 45_237],
        ),
        (
            Variant::Atomic,
            "rn1qkb1r/p5pp/2p5/3p4/N3P3/5P2/PPP4P/R1BQK3 w Qkq - 0 1",
            &[28, 833, 23_353],
        ),
        (
            Variant::ThreeCheck,
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 1+1 0 1",
            &[48, 2_039, 97_848],
        ),
        (
            Variant::RacingKings,
            "4brn1/2K2k2/8/8/8/8/8/8 w - - 0 1",
            &[6, 33, 178, 3_151],
        ),
    ] {
        counts(variant, fen, wanted);
    }
}

fn after(variant: Variant, fen: &str, moves: &str) -> Game {
    let mut game = Game::from_fen(variant, fen).unwrap();
    for text in moves.split_whitespace() {
        let mv = game
            .find_san(text)
            .unwrap_or_else(|| panic!("{text} is not legal in {}", game.to_fen()));
        game = game.play(mv);
    }
    game
}

#[test]
fn every_variant_ends_as_it_should() {
    let won = |winner, how| {
        Some(Verdict {
            winner: Some(winner),
            how,
        })
    };
    let (white, black) = (Color::White, Color::Black);
    for (variant, fen, moves, wanted) in [
        (
            Variant::KingOfTheHill,
            "4k3/8/8/8/8/3K4/8/8 w - - 0 1",
            "Kd4",
            won(white, Ending::KingOnTheHill),
        ),
        (
            Variant::ThreeCheck,
            start_of(Variant::ThreeCheck),
            "e4 f6 Qh5+ g6 Qxg6+ hxg6 Bb5 a6 Bxd7+",
            won(white, Ending::ThirdCheck),
        ),
        (
            Variant::Antichess,
            "8/8/8/8/8/2k5/1P6/8 w - - 0 1",
            "bxc3",
            won(black, Ending::NothingLeft),
        ),
        (
            Variant::Antichess,
            "8/8/8/p7/P7/8/8/8 w - - 0 1",
            "",
            won(white, Ending::NoMove),
        ),
        (
            Variant::Atomic,
            start_of(Variant::Atomic),
            "Nf3 a6 Ng5 a5 Nxf7",
            won(white, Ending::KingBlownUp),
        ),
        (
            Variant::Horde,
            "4k3/8/8/8/8/8/r7/P7 b - - 0 1",
            "Rxa1",
            won(black, Ending::HordeTaken),
        ),
        (
            Variant::RacingKings,
            "8/K7/8/8/8/8/7k/8 w - - 0 1",
            "Ka8",
            won(white, Ending::RaceWon),
        ),
        (
            Variant::RacingKings,
            "8/K6k/8/8/8/8/8/8 w - - 0 1",
            "Ka8 Kh8",
            Some(Verdict {
                winner: None,
                how: Ending::RaceDrawn,
            }),
        ),
        (
            Variant::RacingKings,
            "8/K6k/8/8/8/8/8/8 w - - 0 1",
            "Ka8",
            None,
        ),
        (
            Variant::Standard,
            start_of(Variant::Standard),
            "f3 e5 g4 Qh4",
            won(black, Ending::Checkmate),
        ),
    ] {
        assert_eq!(
            after(variant, fen, moves).verdict(),
            wanted,
            "{variant}, {moves}"
        );
    }
}

#[test]
fn captured_pieces_go_into_the_hand_and_come_back() {
    let game = after(
        Variant::Crazyhouse,
        start_of(Variant::Crazyhouse),
        "e4 d5 exd5 Qxd5 Nc3 Qxd2+ Bxd2",
    );
    assert_eq!(
        game.to_fen(),
        "rnb1kbnr/ppp1pppp/8/8/8/2N5/PPPB1PPP/R2QKBNR[QPpp] b KQkq - 0 4"
    );
    let dropped = after(Variant::Crazyhouse, &game.to_fen(), "P@d3 Q@d5");
    assert_eq!(
        dropped.to_fen(),
        "rnb1kbnr/ppp1pppp/8/3Q4/8/2Np4/PPPB1PPP/R2QKBNR[Pp] b KQkq - 2 5"
    );
    // A promoted piece is a pawn again in the hand of the other side.
    let taken = after(
        Variant::Crazyhouse,
        "r3k3/1P6/8/8/8/8/8/4K3[] w q - 0 1",
        "b8=Q+ Rxb8",
    );
    assert_eq!(taken.to_fen(), "1r2k3/8/8/8/8/8/8/4K3[p] w - - 0 2");
}

#[test]
fn positions_and_moves_survive_being_written() {
    for variant in Variant::ALL {
        let mut game = Game::new(variant);
        let mut seed = 7_u64;
        for _ in 0..120 {
            let moves = game.legal_moves();
            if moves.is_empty() {
                game = Game::new(variant);
                continue;
            }
            let fen = game.to_fen();
            assert_eq!(Game::from_fen(variant, &fen), Ok(game), "{variant}, {fen}");
            for &mv in moves.iter() {
                assert_eq!(game.find_uci(&mv.to_uci(true)), Some(mv), "{fen}");
                assert_eq!(game.find_uci(&mv.to_uci(false)), Some(mv), "{fen}");
                assert_eq!(game.find_san(&game.san(mv)), Some(mv), "{fen}");
            }
            seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
            game = game.play(moves[(seed >> 33) as usize % moves.len()]);
        }
    }
}

#[test]
fn variants_are_known_by_all_their_names() {
    for variant in Variant::ALL {
        assert_eq!(variant.uci().parse(), Ok(variant));
        assert_eq!(variant.label().parse(), Ok(variant));
    }
    assert_eq!("Chess960".parse(), Ok(Variant::Standard));
    assert!("shogi".parse::<Variant>().is_err());
}

#[test]
fn the_960_starts_are_all_different_and_legal() {
    assert_eq!(chess960_start(518), start_of(Variant::Standard));
    let mut seen = std::collections::HashSet::new();
    for number in 0..960 {
        let fen = chess960_start(number);
        let game = Game::from_fen(Variant::Standard, &fen).unwrap();
        assert!(game.to_fen().contains(" w "), "{fen}");
        let row = &fen[..8];
        let at = |piece: char| {
            row.match_indices(piece)
                .map(|(at, _)| at)
                .collect::<Vec<_>>()
        };
        assert_ne!(at('b')[0] % 2, at('b')[1] % 2, "{fen}");
        assert!(at('r')[0] < at('k')[0] && at('k')[0] < at('r')[1], "{fen}");
        assert!(seen.insert(fen));
    }
}

#[test]
fn impossible_positions_are_refused() {
    for (variant, fen) in [
        (Variant::Standard, "8/8/8/8/8/8/8/K7 w - - 0 1"),
        (Variant::Standard, "4k2R/8/8/8/8/8/8/K7 w - - 0 1"),
        (Variant::Horde, "4k3/8/8/8/8/8/8/4K3 w - - 0 1"),
        (Variant::Crazyhouse, "4k3/8/8/8/8/8/8/4K3[K] w - - 0 1"),
        (Variant::ThreeCheck, "4k3/8/8/8/8/8/8/4K3 w - - 9+9 0 1"),
        (Variant::Atomic, "8/8/8/8/8/8/8/8 w - - 0 1"),
    ] {
        assert!(Game::from_fen(variant, fen).is_err(), "{variant}, {fen}");
    }
}
