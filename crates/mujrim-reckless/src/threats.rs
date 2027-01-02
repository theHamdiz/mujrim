//! Threat inputs: one for every "this piece on this square attacks that piece on
//! that square", and how they change from one position to the next.

use position::{Attack, Color, Kind, Piece, Position, Squares};

/// Inputs of the published network.
pub const INPUTS: usize = 66_864;
const ABSENT: u32 = u32::MAX;

/// For every attacking kind, the slot of each kind it can attack. Attacks that
/// never matter or are implied by others have no input.
const SLOTS: [[Option<u32>; 6]; 6] = [
    [Some(0), Some(1), None, Some(2), None, None],
    [Some(0), Some(1), Some(2), Some(3), Some(4), None],
    [Some(0), Some(1), Some(2), Some(3), None, None],
    [Some(0), Some(1), Some(2), Some(3), None, None],
    [Some(0), Some(1), Some(2), Some(3), Some(4), None],
    [Some(0), Some(1), Some(2), Some(3), None, None],
];
const SLOT_COUNTS: [u32; 6] = [3, 5, 4, 4, 5, 4];

/// Tables by piece as White sees them. Black sees its own pieces as White's.
/// Four unused rows make the index a mask.
struct Layout {
    /// Squares each piece attacks on an empty board.
    reach: [[u64; 64]; 16],
    /// First input of an attacker and its target, or `ABSENT`. The second one is
    /// for attacks towards a higher square.
    pairs: [[[u32; 2]; 16]; 16],
    /// Attacks of the same piece from lower squares.
    before: [[u32; 64]; 16],
}

const fn empty_board_reach(piece: usize, from: usize) -> u64 {
    let (file, rank) = (from as i32 % 8, from as i32 / 8);
    if piece % 6 == 0 && (rank == 0 || rank == 7) {
        return 0;
    }
    let mut reach = 0;
    let mut to = 0;
    while to < 64 {
        let (files, ranks) = (to % 8 - file, to / 8 - rank);
        let (across, along) = (files.abs(), ranks.abs());
        let straight = across == 0 || along == 0;
        let attacks = match piece % 6 {
            0 => across == 1 && ranks == if piece < 6 { 1 } else { -1 },
            1 => across * along == 2,
            2 => across == along,
            3 => straight,
            4 => straight || across == along,
            _ => across <= 1 && along <= 1,
        };
        if attacks && to != from as i32 {
            reach |= 1 << to;
        }
        to += 1;
    }
    reach
}

/// The index of a piece the file calls `number`.
const fn numbered(number: usize) -> usize {
    Piece::new(Color::ALL[number / 6], Kind::ALL[number % 6]).index()
}

static LAYOUT: Layout = {
    let mut layout = Layout {
        reach: [[0; 64]; 16],
        pairs: [[[ABSENT; 2]; 16]; 16],
        before: [[0; 64]; 16],
    };
    let mut next = 0;
    // The file numbers White's six kinds first, then Black's.
    let mut number = 0;
    while number < 12 {
        let piece = numbered(number);
        let mut attacks = 0;
        let mut from = 0;
        while from < 64 {
            let reach = empty_board_reach(number, from);
            layout.reach[piece][from] = reach;
            layout.before[piece][from] = attacks;
            attacks += reach.count_ones();
            from += 1;
        }
        let kind = number % 6;
        let mut target = 0;
        while target < 12 {
            if let Some(slot) = SLOTS[kind][target % 6] {
                let slot = slot + if target < 6 { 0 } else { SLOT_COUNTS[kind] };
                let first = next + slot * attacks;
                let enemies = (number < 6) != (target < 6);
                // Two of a kind attack each other, so one direction says it all.
                // Pawns of one side only ever attack in one direction.
                let one_way = kind == target % 6 && (enemies || kind != 0);
                layout.pairs[piece][numbered(target)] =
                    [first, if one_way { ABSENT } else { first }];
            }
            target += 1;
        }
        next += 2 * SLOT_COUNTS[kind] * attacks;
        number += 1;
    }
    assert!(next as usize == INPUTS);
    layout
};

/// The input of an attack as `side` sees it, `mirror` being 7 when its king
/// stands on the king's half.
/// Without such an input, the result is not below `INPUTS`.
#[inline(always)]
pub fn input(threat: Attack, side: Color, mirror: usize) -> usize {
    let flip = mirror ^ if side == Color::White { 0 } else { 56 };
    let from = (threat.from.index() ^ flip) & 63;
    let to = (threat.to.index() ^ flip) & 63;
    // Neighbouring indices belong to the two colours of a kind.
    let seen = |piece: Piece| (piece.index() ^ side.index()) & 15;
    let (attacker, target) = (seen(threat.attacker), seen(threat.target));
    let first = LAYOUT.pairs[attacker][target][usize::from(from < to)];
    let nearer = LAYOUT.reach[attacker][from] & ((1 << to) - 1);
    first.saturating_add(LAYOUT.before[attacker][from] + nearer.count_ones()) as usize
}

/// Calls `each` with every threat on the board.
pub fn all(position: &Position, mut each: impl FnMut(Attack)) {
    let occupied = position.occupied();
    for from in Squares(occupied) {
        let targets = position.attacks_from(from) & occupied;
        for to in Squares(targets) {
            if let (Some(attacker), Some(target)) = (position.piece_on(from), position.piece_on(to))
            {
                each(Attack {
                    attacker,
                    from,
                    target,
                    to,
                });
            }
        }
    }
}

const _: () = assert!(Kind::ALL.len() == SLOTS.len());

#[cfg(test)]
mod tests {
    use position::Square;

    use super::*;

    #[test]
    fn every_input_belongs_to_one_threat() {
        let mut owners = vec![0u8; INPUTS];
        for attacker in Piece::ALL {
            for target in Piece::ALL {
                for from in 0..64 {
                    let seen = attacker.kind().index() + 6 * attacker.color().index();
                    for to in Squares(empty_board_reach(seen, from)) {
                        let from = Square::new(from);
                        let threat = Attack {
                            attacker,
                            from,
                            target,
                            to,
                        };
                        if let Some(owner) = owners.get_mut(input(threat, Color::White, 0)) {
                            *owner += 1;
                        }
                    }
                }
            }
        }
        assert!(owners.iter().all(|&count| count <= 1));
        // Inputs without a threat belong to the direction that is left out.
        let used = owners.iter().filter(|&&count| count == 1).count();
        assert!(used > INPUTS * 3 / 5, "{used}");
    }
}
