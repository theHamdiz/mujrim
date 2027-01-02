//! What the evaluation looks at. Each name is where the numbers of one thing
//! begin in the list of weights, with the comment saying how they are ordered.

macro_rules! terms {
    ($($(#[$comment:meta])* $name:ident = $size:expr;)*) => {
        #[expect(non_camel_case_types, clippy::upper_case_acronyms)]
        enum Name { $($name),* }

        const SIZES: &[usize] = &[$($size),*];

        $($(#[$comment])* pub const $name: usize = start(Name::$name as usize);)*

        /// How many weights there are.
        pub const COUNT: usize = start(SIZES.len());

        /// Names and places, for whoever writes or checks the weights.
        pub const ALL: &[(&str, usize, usize)] =
            &[$((stringify!($name), $name, $size)),*];
    };
}

/// Adds up the sizes of everything before a name.
const fn start(name: usize) -> usize {
    let (mut sum, mut index) = (0, 0);
    while index < name {
        sum += SIZES[index];
        index += 1;
    }
    sum
}

/// Places of a king: four files from its edge to the middle, by three groups of ranks.
pub const ZONES: usize = 4 * 3;

// Ranks count from the side a piece belongs to. Files are turned so that the king
// that matters stands on the right half.
terms! {
    /// By where the own king stands, then kind, then square.
    PLACE = ZONES * 6 * 64;
    /// The same by where the other king stands.
    PLACE_THEIRS = ZONES * 6 * 64;
    /// To have the move.
    MOVE = 1;

    /// Pawns by rank: beside another one, and guarded by one or two.
    BESIDE = 8;
    GUARDED = 2 * 8;
    /// By distance of the file from the edge.
    ALONE = 4;
    DOUBLED = 4;
    /// Cannot be guarded any more, and may or may not be attacked along the file.
    BEHIND = 2;
    /// Attacks a pawn.
    LEVER = 8;
    /// Free of enemy pawns but for those its neighbours can outnumber.
    HOPEFUL = 8;
    PASSED = 8;
    PASSED_GUARDED = 8;
    /// By rank from the fourth on, then by steps of the king to the square in front.
    PASSED_OUR_KING = 4 * 8;
    PASSED_THEIR_KING = 4 * 8;
    /// The square in front: taken by us or them, attacked, guarded.
    PASSED_BLOCKED = 2 * 8;
    PASSED_ATTACKED = 8;
    PASSED_HELPED = 8;
    /// Nothing attacks any square up to the last rank.
    PASSED_FREE = 8;
    /// A rook on the file behind it, ours or theirs.
    PASSED_ROOK = 2;

    /// The three files around the king: the nearest own pawn before it by the
    /// distance of the file from the edge and the rank, zero being none.
    SHELTER = 4 * 8;
    /// The same for the nearest enemy pawn, free or held up by one of ours.
    STORM = 2 * 4 * 8;
    /// Files at the king without own pawns, and without any.
    KING_FILE = 2;

    /// By the number of squares that are worth going to.
    KNIGHT_REACH = 9;
    BISHOP_REACH = 14;
    ROOK_REACH = 15;
    QUEEN_REACH = 28;
    /// For knight, bishop, rook and queen, by the steps to either king.
    NEAR_THEIR_KING = 4 * 8;
    NEAR_OUR_KING = 4 * 8;
    /// Knight or bishop where no pawn can attack it, guarded by a pawn or not.
    OUTPOST = 2 * 2;
    /// Knight or bishop right behind a pawn.
    COVERED = 2;
    /// Two bishops, by the number of own pawns.
    PAIR = 9;
    /// Every knight and every rook, by the number of own pawns.
    KNIGHT_PAWNS = 9;
    ROOK_PAWNS = 9;
    /// Own pawns on the colour of a bishop.
    BISHOP_PAWNS = 9;
    /// A bishop that sees both squares of the centre on its diagonal.
    BISHOP_CENTRE = 1;
    /// Enemy pawns on the diagonals of a bishop.
    BISHOP_TARGETS = 1;
    /// Our piece that may not leave the line to its king, by kind.
    PINNED = 5;
    /// A rook on a file without own pawns, and without any.
    ROOK_FILE = 2;
    /// A rook on the file of an enemy queen.
    ROOK_QUEEN = 1;

    /// By whether it is our move, attacking kind, attacked kind, and whether the
    /// attacked piece is unguarded.
    THREAT = 2 * 6 * 5 * 2;
    /// Pieces that a pawn can attack by a safe step.
    STEP_THREAT = 1;
    /// Safe squares from which a knight, bishop or rook attacks the queen.
    QUEEN_THREAT = 3;
    /// Squares both sides attack, where they have no pawn and are not twice there.
    CONTESTED = 1;
    /// Safe squares for a check by knight, bishop, rook and queen: one or more.
    CHECK = 4 * 2;
    /// Squares in the own half that are ours alone.
    SPACE = 1;

    /// How a piece stands to every pawn: by whose pawn it is and its square from the
    /// second rank on, then by kind and square of the piece.
    TO_PAWN = 2 * 48 * 5 * 64;
    /// How a pawn stands to every other one, in the same order.
    PAWN_TO_PAWN = 2 * 48 * 48;

    /// From here on, points add up to the danger that a king is in, which grows
    /// with its square. Pieces that look at the squares around the king, and how
    /// many of these they see.
    AIMED = 4;
    AIMED_SQUARES = 4;
    /// Squares around the king that we attack and only king or queen guard.
    WEAK = 1;
    /// Safe checks by kind, one or several, and checks that can be answered.
    SAFE_CHECK = 4 * 2;
    OTHER_CHECK = 4;
    /// Pieces of either side between our slider and the king.
    SCREEN = 2;
    /// What is attacked on the three files at the king, and what is defended there.
    FLANK = 1;
    FLANK_TWICE = 1;
    FLANK_GUARD = 1;
    /// A knight or bishop of theirs beside their king.
    BODYGUARD = 2;
    /// No pawn of theirs on a file around the king.
    BARE_FILE = 1;
    QUEENLESS = 1;
    DANGER_BASE = 1;

    /// From here on, endgame points that help whoever is better: how much there is
    /// left to play for.
    HOPE_PAWNS = 1;
    HOPE_PASSED = 1;
    HOPE_BOTH_WINGS = 1;
    HOPE_PAWN_ENDING = 1;
    HOPE_KINGS_APART = 1;
    HOPE_ENTERED = 1;
    HOPE_BASE = 1;
}

/// The terms that measure danger.
pub const DANGER: std::ops::Range<usize> = AIMED..HOPE_PAWNS;
/// The terms that say how much is left to play for.
pub const HOPE: std::ops::Range<usize> = HOPE_PAWNS..COUNT;

/// What is left of an advantage in the endgame, in 64ths: for the stronger side by
/// kind of ending and its number of pawns.
pub const SHARE_KINDS: usize = 4;
pub const SHARES: usize = SHARE_KINDS * 9;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terms_follow_each_other() {
        let mut next = 0;
        for &(name, start, size) in ALL {
            assert_eq!(start, next, "{name}");
            next += size;
        }
        assert_eq!(next, COUNT);
    }
}
