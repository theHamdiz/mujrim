//! GUI integration: board, book, and dedicated-engine discovery.
//!
//! The app links no engine. It starts them as programs of their own.

use types::{Board, Color, Piece, Square};

fn setup() {
    types::init();
}

/// A Polyglot book with 1. e4, and 1... e5 and 1... c5 in reply.
fn load_opening_book() -> types::book::OpeningBook {
    const START: u64 = 0x463b_9618_1691_fc9c;
    const AFTER_E4: u64 = 0x823c_9b50_fd11_4196;
    let squares = |from: u16, to: u16| (from / 8) << 9 | (from % 8) << 6 | (to / 8) << 3 | (to % 8);
    let entries = [
        (START, squares(12, 28), 1_u16),
        (AFTER_E4, squares(52, 36), 2),
        (AFTER_E4, squares(50, 34), 1),
    ];
    let bytes: Vec<u8> = entries
        .iter()
        .flat_map(|(key, name, weight)| {
            let mut entry = [0; 16];
            entry[..8].copy_from_slice(&key.to_be_bytes());
            entry[8..10].copy_from_slice(&name.to_be_bytes());
            entry[10..12].copy_from_slice(&weight.to_be_bytes());
            entry
        })
        .collect();
    types::book::OpeningBook::from_bytes(&bytes).expect("a book")
}

#[test]
fn test_startpos_has_20_legal_moves() {
    setup();
    let mut board = Board::new();
    let moves = board.generate_legal_moves();
    assert_eq!(
        moves.len(),
        20,
        "Starting position should have exactly 20 legal moves"
    );
}

#[test]
fn test_piece_detection_startpos() {
    setup();
    let board = Board::new();
    assert_eq!(
        board.piece_on(Square::from_index(0)),
        Some((Piece::Rook, Color::White))
    );
}

#[test]
fn test_fen_round_trip() {
    setup();
    let fens = [
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    ];
    for fen in fens {
        let mut board =
            Board::from_fen(fen).unwrap_or_else(|_| panic!("Failed to parse FEN: {fen}"));
        let legal = board.generate_legal_moves();
        assert!(!legal.is_empty(), "Position should have legal moves: {fen}");
    }
}

#[test]
fn test_opening_book_returns_move_for_startpos() {
    setup();
    let book = load_opening_book();
    let board = Board::new();
    let mv = book.probe(&board);
    assert!(
        mv.is_some(),
        "Opening book should have at least one move for the starting position"
    );
}

#[test]
fn test_opening_book_move_is_legal() {
    setup();
    let book = load_opening_book();
    let mut board = Board::new();
    let book_move = book
        .probe(&board)
        .expect("Book should return a move for startpos");
    let legal = board.generate_legal_moves();
    assert!(
        legal
            .iter()
            .any(|mv| mv.from == book_move.from && mv.to == book_move.to),
        "Book move should be in the legal moves list"
    );
}

#[test]
fn test_opening_book_move_after_e4() {
    setup();
    let book = load_opening_book();
    let mut board = Board::new();
    let e2 = Square::from_index(12);
    let e4 = Square::from_index(28);
    let moves = board.generate_legal_moves();
    let e2e4 = moves
        .iter()
        .find(|mv| mv.from == e2 && mv.to == e4)
        .expect("e2e4 should be legal");
    board.make_move(*e2e4);
    let book_reply = book.probe(&board);
    assert!(
        book_reply.is_some(),
        "Opening book should have a reply to 1. e4"
    );
    let reply = book_reply.unwrap();
    assert_eq!(reply.to_uci(), "e7e5", "the move with the most weight");
    let legal_after = board.generate_legal_moves();
    assert!(
        legal_after
            .iter()
            .any(|mv| mv.from == reply.from && mv.to == reply.to),
        "Book reply to 1. e4 should be a legal move"
    );
}
