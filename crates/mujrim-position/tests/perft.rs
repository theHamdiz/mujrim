//! Counts published at <https://www.chessprogramming.org/Perft_Results>, and
//! consistency checks over random games.

use mujrim_position::{Kind, Move, MoveList, NOISY, Position, QUIET, STARTPOS};

const STANDARD: [(&str, u32, u64); 6] = [
    (STARTPOS, 5, 4_865_609),
    (
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        4,
        4_085_603,
    ),
    ("8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1", 6, 11_030_083),
    (
        "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
        5,
        15_833_292,
    ),
    (
        "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        4,
        2_103_487,
    ),
    (
        "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
        4,
        3_894_594,
    ),
];

/// The first Chess960 positions of the published list.
const CHESS960: [(&str, u32, u64); 3] = [
    (
        "bqnb1rkr/pp3ppp/3ppn2/2p5/5P2/P2P4/NPP1P1PP/BQ1BNRKR w HFhf - 2 9",
        4,
        326_672,
    ),
    (
        "2nnrbkr/p1qppppp/8/1ppb4/6PP/3PP3/PPP2P2/BQNNRBKR w HEhe - 1 9",
        4,
        667_366,
    ),
    (
        "b1q1rrkb/pppppppp/3nn3/8/P7/1PPP4/4PPPP/BQNNRKRB w GE - 1 9",
        4,
        273_318,
    ),
];

#[test]
fn move_counts_match_the_published_ones() {
    for (fen, depth, nodes) in STANDARD.into_iter().chain(CHESS960) {
        assert_eq!(
            Position::from_fen(fen).unwrap().perft(depth),
            nodes,
            "{fen}"
        );
    }
}

/// Plays random games and hands every position to `check`.
fn random_games(games: u64, mut check: impl FnMut(&Position)) {
    let starts: Vec<&str> = STANDARD
        .iter()
        .chain(&CHESS960)
        .map(|entry| entry.0)
        .collect();
    for game in 0..games {
        let mut state = game * 0x9E37_79B9 + 1;
        let mut position = Position::from_fen(starts[game as usize % starts.len()]).unwrap();
        for _ in 0..120 {
            check(&position);
            let moves = position.legal_moves();
            if moves.is_empty() {
                break;
            }
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            position = position.play(moves[state as usize % moves.len()], &mut ());
        }
    }
}

#[test]
fn incremental_state_matches_a_position_read_from_scratch() {
    random_games(400, |position| {
        let mut fresh = Position::from_fen(&position.to_fen()).unwrap();
        assert_eq!(fresh.halfmoves(), position.halfmoves());
        // Rook squares of lost rights may differ and mean nothing.
        assert_eq!(fresh.to_fen(), position.to_fen());
        assert_eq!(fresh.key(), position.key());
        assert_eq!(fresh.pawn_key(), position.pawn_key());
        assert_eq!(fresh.checkers(), position.checkers());
        assert_eq!(fresh.pinned(), position.pinned());
        assert_eq!(fresh.threats(), position.threats());
        if !position.in_check() {
            fresh = fresh.pass();
            assert_eq!(fresh.pass().key(), without_en_passant(position).key());
        }
    });
}

fn without_en_passant(position: &Position) -> Position {
    let fen = position.to_fen();
    let mut fields: Vec<&str> = fen.split(' ').collect();
    fields[3] = "-";
    Position::from_fen(&fields.join(" ")).unwrap()
}

#[test]
fn legality_test_accepts_exactly_the_generated_moves() {
    random_games(20, |position| {
        let generated = position.legal_moves();
        for bits in 0..=u16::MAX {
            let mv = Move::from_bits(bits);
            assert_eq!(
                position.is_legal(mv),
                generated.contains(&mv),
                "{mv:?} {bits:#06x} in {}",
                position.to_fen()
            );
        }
    });
}

#[test]
fn noisy_and_quiet_moves_split_the_legal_ones() {
    random_games(200, |position| {
        let (mut noisy, mut quiet) = (MoveList::new(), MoveList::new());
        position.generate::<NOISY>(&mut noisy);
        position.generate::<QUIET>(&mut quiet);
        assert!(noisy.iter().all(|mv| mv.is_noisy()));
        assert!(quiet.iter().all(|mv| !mv.is_noisy()));
        assert_eq!(noisy.len() + quiet.len(), position.legal_moves().len());
    });
}

const VALUES: [i32; 6] = [100, 300, 300, 500, 900, 20_000];

/// Best result of capturing on one square by trying every order of captures.
fn best_exchange(position: &Position, mv: Move) -> i32 {
    let mut gain = position.captured(mv).map_or(0, |kind| VALUES[kind.index()]);
    if let Some(kind) = mv.promotion() {
        gain += VALUES[kind.index()] - VALUES[Kind::Pawn.index()];
    }
    let next = position.play(mv, &mut ());
    let reply = next
        .legal_moves()
        .iter()
        .filter(|reply| reply.is_capture() && !reply.is_en_passant() && reply.to() == mv.to())
        .map(|&reply| best_exchange(&next, reply))
        .max();
    gain - reply.unwrap_or(0).max(0)
}

#[test]
fn exchanges_match_trying_every_capture() {
    // Without pins or checks the quick answer and the full search must agree.
    let cases = [
        ("4k3/8/3p4/4p3/3P1P2/8/8/4K3 w - - 0 1", "d4e5"),
        ("4k3/8/3p4/4p3/8/3N4/4R3/4K3 w - - 0 1", "d3e5"),
        ("2r1k3/2r5/8/8/2p5/8/2R5/2R1K3 w - - 0 1", "c2c4"),
        ("4k3/8/2n5/4p3/3P4/2B5/1Q6/4K3 w - - 0 1", "d4e5"),
        ("3rk3/2P5/8/8/8/8/8/4K3 w - - 0 1", "c7d8q"),
        ("4k3/4r3/8/8/4n3/3P4/8/4KR2 w - - 0 1", "d3e4"),
        ("1k6/8/8/q3n3/8/5N2/6B1/4R1K1 w - - 0 1", "f3e5"),
    ];
    for (fen, name) in cases {
        let position = Position::from_fen(fen).unwrap();
        let mv = position.parse_move(name).unwrap();
        let exact = best_exchange(&position, mv);
        for threshold in [exact - 100, exact - 1, exact] {
            assert!(
                position.exchange_gains(mv, threshold, &VALUES),
                "{fen} {threshold}"
            );
        }
        for threshold in [exact + 1, exact + 100] {
            assert!(
                !position.exchange_gains(mv, threshold, &VALUES),
                "{fen} {threshold}"
            );
        }
    }
}

#[test]
fn castling_is_written_and_read_in_both_notations() {
    let position = Position::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
    let mv = position.parse_move("e1g1").unwrap();
    assert_eq!(position.parse_move("e1h1"), Some(mv));
    assert_eq!(
        (mv.to_uci(false), mv.to_uci(true)),
        ("e1g1".into(), "e1h1".into())
    );
    assert_eq!(
        position.play(mv, &mut ()).to_fen(),
        "r3k2r/8/8/8/8/8/8/R4RK1 b kq - 1 1"
    );
}

#[test]
fn unusable_positions_are_refused() {
    for fen in [
        "",
        "8/8/8/8/8/8/8/8 w - - 0 1",
        "4k3/8/8/8/8/8/8 w - - 0 1",
        "4k3/9/8/8/8/8/8/4K3 w - - 0 1",
        "4k3/44p/8/8/8/8/8/4K3 w - - 0 1",
        "4k3/8/8/8/8/8/8/4K3 x - - 0 1",
        "4k2P/8/8/8/8/8/8/4K3 w - - 0 1",
        "4k3/4R3/8/8/8/8/8/4K3 w - - 0 1",
        "4k3/8/8/8/8/8/8/4K3 w Z - 0 1",
        "4k3/8/8/8/8/8/8/4K3 w - z9 0 1",
        "4k3/é/8/8/8/8/8/4K3 w - - 0 1",
        "4k3/8/8/8/8/8/8/3KK3 w - - 0 1",
    ] {
        assert!(Position::from_fen(fen).is_err(), "{fen:?}");
    }
    // Rights and en passant squares that cannot be true are dropped.
    let position = Position::from_fen("4k3/8/8/8/8/8/8/4K3 w KQkq e6 0 1").unwrap();
    assert_eq!(position.to_fen(), "4k3/8/8/8/8/8/8/4K3 w - - 0 1");
}

#[test]
fn dead_draws_are_recognised() {
    for (fen, dead) in [
        ("4k3/8/8/8/8/8/8/4K3 w - - 0 1", true),
        ("4k3/8/8/8/8/8/8/4KN2 w - - 0 1", true),
        ("2b1k3/8/8/8/8/8/8/4KB2 w - - 0 1", true),
        ("5bk1/8/8/8/8/8/8/4KB2 w - - 0 1", false),
        ("4k3/8/8/8/8/8/8/3NKN2 w - - 0 1", false),
        ("4k3/8/8/8/8/8/4P3/4K3 w - - 0 1", false),
    ] {
        assert_eq!(
            Position::from_fen(fen).unwrap().is_dead_draw(),
            dead,
            "{fen}"
        );
    }
}
