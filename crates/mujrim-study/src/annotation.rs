//! Deterministic move-quality annotations for coaching and game review.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveAnnotation {
    Omega,
    Sigma,
    Alpha,
    Best,
    Excellent,
    Good,
    Ok,
    /// The only legal move.
    Forced,
    Book,
    Novelty,
    /// Not the best, but only one reply answers it.
    Tricky,
    Inaccuracy,
    Mistake,
    Blunder,
}

impl MoveAnnotation {
    pub const ALL: &[Self] = &[
        Self::Omega,
        Self::Sigma,
        Self::Alpha,
        Self::Best,
        Self::Excellent,
        Self::Good,
        Self::Ok,
        Self::Forced,
        Self::Book,
        Self::Novelty,
        Self::Tricky,
        Self::Inaccuracy,
        Self::Mistake,
        Self::Blunder,
    ];

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Omega => "!!!",
            Self::Sigma => "!!",
            Self::Alpha => "!",
            Self::Best => "★",
            Self::Excellent => "✓✓",
            Self::Good => "✓",
            Self::Ok => "~",
            Self::Forced => "□",
            Self::Book => "B",
            Self::Novelty => "N",
            Self::Tricky => "!?",
            Self::Inaccuracy => "?!",
            Self::Mistake => "?",
            Self::Blunder => "??",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Omega => "Omega (the rarest)",
            Self::Sigma => "Sigma (brilliant)",
            Self::Alpha => "Alpha (great move)",
            Self::Best => "GOAT (best move)",
            Self::Excellent => "Chad (excellent)",
            Self::Good => "Based (good)",
            Self::Ok => "Mid (OK)",
            Self::Forced => "Cornered (forced)",
            Self::Book => "Nerd (book)",
            Self::Novelty => "Maverick (novelty)",
            Self::Tricky => "Sneaky (tricky)",
            Self::Inaccuracy => "Sloppy (inaccuracy)",
            Self::Mistake => "Stupid (mistake)",
            Self::Blunder => "Clown (blunder)",
        }
    }

    /// Its number in PGN files. Omega has none of its own there, so it takes one that the
    /// standard leaves free. The everyday verdicts are not written down.
    pub const fn nag(self) -> Option<u8> {
        Some(match self {
            Self::Alpha => 1,
            Self::Mistake => 2,
            Self::Sigma => 3,
            Self::Blunder => 4,
            Self::Tricky => 5,
            Self::Inaccuracy => 6,
            Self::Forced => 7,
            Self::Novelty => 146,
            Self::Omega => 250,
            Self::Best | Self::Excellent | Self::Good | Self::Ok | Self::Book => return None,
        })
    }

    pub fn from_nag(nag: u8) -> Option<Self> {
        let mut all = Self::ALL.iter().copied();
        all.find(|verdict| verdict.nag() == Some(nag))
    }

    /// The verdict that somebody wrote behind a move, as in "Nf3!".
    pub fn from_sign(sign: &str) -> Option<Self> {
        let mut all = Self::ALL.iter().copied();
        all.find(|verdict| verdict.nag().is_some() && verdict.symbol() == sign)
    }

    /// When a move gets it, for the guide to the signs.
    pub const fn meaning(self) -> &'static str {
        match self {
            Self::Omega => "The only way to win: a sacrifice, or a move that brings zugzwang.",
            Self::Sigma => {
                "A sacrifice that works, a hard defence, or a trade at the right moment."
            }
            Self::Alpha => "The only good move, also in defence or in a trade.",
            Self::Best => "The engine's choice, or as good.",
            Self::Excellent => "Almost the best.",
            Self::Good => "Fine, but there was better.",
            Self::Ok => "Loses a little.",
            Self::Forced => "The only legal move.",
            Self::Book => "Known from the openings.",
            Self::Novelty => "Good, and new in a known opening.",
            Self::Tricky => "Not the best, but it sets a trap.",
            Self::Inaccuracy => "Gives something away.",
            Self::Mistake => "Gives a lot away.",
            Self::Blunder => "Can lose the game.",
        }
    }

    /// The colour of its badge and of the squares of the move.
    pub const fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Omega => (230, 158, 28),
            Self::Sigma => (52, 168, 160),
            Self::Alpha => (92, 139, 176),
            Self::Best => (104, 152, 44),
            Self::Excellent => (122, 142, 52),
            Self::Good => (142, 174, 100),
            Self::Ok => (176, 164, 118),
            // Neither good nor bad.
            Self::Forced => (138, 148, 160),
            Self::Book => (182, 122, 66),
            Self::Novelty => (196, 128, 110),
            Self::Tricky => (146, 112, 164),
            Self::Inaccuracy => (234, 188, 88),
            Self::Mistake => (226, 142, 52),
            Self::Blunder => (206, 62, 50),
        }
    }
}

/// What a move does that can make it more than a good one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idea {
    /// It gives something for which less comes back.
    Sacrifice,
    /// The opponent would be fine without having to move, and is not.
    Zugzwang,
    /// It trades pieces of the same worth, or offers to.
    Trade,
    /// It takes nothing and gives no check, and the piece did not have to leave anyway.
    Quiet,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnnotationContext {
    /// Best engine score before the move, from the mover's perspective.
    pub best_score_cp: i32,
    /// Score after the played move, from the same perspective.
    pub played_score_cp: i32,
    /// Score of the second-best legal move, when multi-PV analysis is available.
    pub second_best_score_cp: Option<i32>,
    /// What the move gives, from the same perspective, unless the opponent finds the one good
    /// reply.
    pub trap_score_cp: Option<i32>,
    /// Something looks free after the move, and taking it is not the good reply.
    pub offers_bait: bool,
    pub idea: Option<Idea>,
    pub is_best_move: bool,
    /// No other move is legal.
    pub is_forced: bool,
    /// It takes the piece that has just taken, which nobody has to look for.
    pub takes_back: bool,
    pub position_in_opening_database: bool,
    pub move_in_opening_database: bool,
}

impl AnnotationContext {
    pub fn classify(self) -> MoveAnnotation {
        if self.is_forced {
            return MoveAnnotation::Forced;
        }
        if self.move_in_opening_database {
            return MoveAnnotation::Book;
        }

        let cp_loss = self
            .best_score_cp
            .saturating_sub(self.played_score_cp)
            .max(0);
        let probability_loss =
            win_probability(self.best_score_cp) - win_probability(self.played_score_cp);
        // How much of the winning chance every other move would have lost.
        let others_lose = self.second_best_score_cp.map_or(0.0, |score| {
            win_probability(self.best_score_cp) - win_probability(score)
        });

        if self.position_in_opening_database && cp_loss <= 35 && probability_loss <= 0.03 {
            return MoveAnnotation::Novelty;
        }
        // Praise goes by the winning chance alone: a quarter of a pawn is nothing to a side that
        // is six ahead.
        if probability_loss <= 0.005 && self.wins_alone(others_lose) {
            return MoveAnnotation::Omega;
        }
        if probability_loss <= 0.015 && self.is_brilliant(others_lose) {
            return MoveAnnotation::Sigma;
        }
        if probability_loss <= 0.015
            && !self.takes_back
            && self.played_score_cp >= STILL_FINE
            && others_lose >= ONLY_MOVE
        {
            return MoveAnnotation::Alpha;
        }
        if probability_loss > 0.015 && self.sets_a_trap() {
            return MoveAnnotation::Tricky;
        }
        if cp_loss >= 300 || probability_loss >= 0.25 {
            return MoveAnnotation::Blunder;
        }
        if cp_loss >= 150 || probability_loss >= 0.12 {
            return MoveAnnotation::Mistake;
        }
        if cp_loss >= 75 || probability_loss >= 0.05 {
            return MoveAnnotation::Inaccuracy;
        }
        if cp_loss <= 10 || probability_loss <= 0.005 {
            return MoveAnnotation::Best;
        }
        if cp_loss <= 25 || probability_loss <= 0.015 {
            return MoveAnnotation::Excellent;
        }
        if cp_loss <= 60 || probability_loss <= 0.035 {
            return MoveAnnotation::Good;
        }
        MoveAnnotation::Ok
    }

    /// A sacrifice or a zugzwang that wins where nothing else does.
    fn wins_alone(self, others_lose: f64) -> bool {
        let alone = self
            .second_best_score_cp
            .map_or(self.played_score_cp >= 300, |_| others_lose >= ONLY_MOVE);
        matches!(self.idea, Some(Idea::Sacrifice | Idea::Zugzwang))
            && self.is_best_move
            && !self.takes_back
            && self.played_score_cp >= 200
            && alone
    }

    fn is_brilliant(self, others_lose: f64) -> bool {
        if self.takes_back || self.played_score_cp < STILL_FINE {
            return false;
        }
        match self.idea {
            // Where every move wins, giving a piece shows off, unless it is the shortest way.
            Some(Idea::Sacrifice) => self.second_best_score_cp.is_none_or(|score| {
                score < 500 || score < 1_000 && self.best_score_cp - self.played_score_cp <= 15
            }),
            Some(Idea::Zugzwang) => self.second_best_score_cp.is_none_or(|score| score < 400),
            Some(Idea::Trade) => others_lose >= FAR_BETTER,
            Some(Idea::Quiet) => self.holds(others_lose),
            None => false,
        }
    }

    /// Everything else loses, and this does not.
    fn holds(self, others_lose: f64) -> bool {
        others_lose >= FAR_BETTER
            && self.best_score_cp < 100
            && self.second_best_score_cp.is_some_and(|score| score <= LOST)
    }

    /// Why a move is celebrated, in a few words. `None` for all others.
    pub fn praise(self) -> Option<&'static str> {
        let holds = self.second_best_score_cp.is_some_and(|score| score <= LOST)
            && self.best_score_cp < 100;
        Some(match (self.classify(), self.idea) {
            (MoveAnnotation::Omega, Some(Idea::Zugzwang)) => {
                "Zugzwang: every answer loses, and no other move does this."
            }
            (MoveAnnotation::Omega, _) => "A sacrifice that wins, and nothing else does.",
            (MoveAnnotation::Sigma, Some(Idea::Zugzwang)) => {
                "Zugzwang: the opponent would be fine without having to move."
            }
            (MoveAnnotation::Sigma, Some(Idea::Trade)) => {
                "The right moment to trade. Everything else is far worse."
            }
            (MoveAnnotation::Sigma, Some(Idea::Quiet)) => {
                "A quiet move that holds. Everything else loses."
            }
            (MoveAnnotation::Sigma, _) => "A sacrifice that works.",
            (MoveAnnotation::Alpha, _) if holds => "The only move that holds.",
            (MoveAnnotation::Alpha, Some(Idea::Trade)) => "The only good move is this trade.",
            (MoveAnnotation::Alpha, _) => "The only good move.",
            _ => return None,
        })
    }

    /// Every reply but one gives the mover at least what the best move would have. With a bait the
    /// wrong one is easy to play, so it need not cost as much.
    fn sets_a_trap(self) -> bool {
        let wrong_reply_costs = if self.offers_bait { 0.05 } else { 0.08 };
        self.trap_score_cp.is_some_and(|trap| {
            (TRAP_WORTH..=-2 * TRAP_WORTH).contains(&self.played_score_cp)
                && self.best_score_cp - self.played_score_cp < 300
                && trap >= self.best_score_cp
                && win_probability(trap) - win_probability(self.played_score_cp)
                    >= wrong_reply_costs
        })
    }
}

/// A move is the only good one when every other loses this much of the winning chance.
pub const ONLY_MOVE: f64 = 0.10;
/// What every other move has to lose before a quiet move or a trade is brilliant.
const FAR_BETTER: f64 = 0.20;
/// A side that stands worse than this has a lost game.
const LOST: i32 = -200;
/// A move that leaves its side worse than this is not celebrated, however good it is.
const STILL_FINE: i32 = -60;
/// A trap that leaves its side worse than this once it is seen is only a mistake, and a side that
/// stands twice as well needs none.
const TRAP_WORTH: i32 = -150;

/// What a person scores from a position, from 0 to 1. Lichess found the number in the games of its
/// players: <https://lichess.org/page/accuracy>.
pub fn win_probability(score_cp: i32) -> f64 {
    let bounded = f64::from(score_cp.clamp(-4_000, 4_000));
    1.0 / (1.0 + (-0.003_682_08 * bounded).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_annotation_symbols_are_stable() {
        assert_eq!(MoveAnnotation::Omega.symbol(), "!!!");
        assert_eq!(MoveAnnotation::Sigma.symbol(), "!!");
        assert_eq!(MoveAnnotation::Alpha.symbol(), "!");
        assert_eq!(MoveAnnotation::Blunder.symbol(), "??");
        assert_eq!(MoveAnnotation::Mistake.symbol(), "?");
        assert_eq!(MoveAnnotation::Inaccuracy.symbol(), "?!");
        assert_eq!(MoveAnnotation::Novelty.symbol(), "N");
    }

    #[test]
    fn omega_is_the_only_way_to_win() {
        let context = AnnotationContext {
            best_score_cp: 350,
            played_score_cp: 348,
            second_best_score_cp: Some(100),
            idea: Some(Idea::Sacrifice),
            is_best_move: true,
            ..Default::default()
        };
        assert_eq!(context.classify(), MoveAnnotation::Omega);
        let zugzwang = AnnotationContext {
            idea: Some(Idea::Zugzwang),
            ..context
        };
        assert_eq!(zugzwang.classify(), MoveAnnotation::Omega);
        assert!(
            zugzwang
                .praise()
                .is_some_and(|why| why.starts_with("Zugzwang"))
        );
        // Another move wins as well.
        let one_of_two = AnnotationContext {
            second_best_score_cp: Some(330),
            ..zugzwang
        };
        assert_eq!(one_of_two.classify(), MoveAnnotation::Sigma);
        // A quiet move that only wins the same is good, and no more.
        let quiet = AnnotationContext {
            idea: Some(Idea::Quiet),
            ..context
        };
        assert_eq!(quiet.classify(), MoveAnnotation::Alpha);
    }

    #[test]
    fn an_alpha_move_is_the_one_that_holds_what_all_others_lose() {
        let alpha = AnnotationContext {
            best_score_cp: 40,
            played_score_cp: 40,
            second_best_score_cp: Some(-140),
            is_best_move: true,
            ..Default::default()
        };
        assert_eq!(alpha.classify(), MoveAnnotation::Alpha);
        let changed = |change: fn(&mut AnnotationContext)| {
            let mut context = alpha;
            change(&mut context);
            context.classify()
        };
        // There is nothing alpha about the only legal move, or about taking back.
        assert_eq!(changed(|c| c.is_forced = true), MoveAnnotation::Forced);
        assert_eq!(changed(|c| c.takes_back = true), MoveAnnotation::Best);
        assert_eq!(
            changed(|c| c.second_best_score_cp = Some(20)),
            MoveAnnotation::Best
        );
        // Where everything wins, a larger number makes no difference.
        assert_eq!(
            changed(
                |c| (c.best_score_cp, c.played_score_cp, c.second_best_score_cp) =
                    (1_500, 1_500, Some(1_200))
            ),
            MoveAnnotation::Best
        );
    }

    #[test]
    fn chances_are_those_of_lichess() {
        let percent = |score| (win_probability(score) * 100.0).round() as i32;
        assert_eq!([0, 100, 300, -200].map(percent), [50, 59, 75, 32]);
    }

    #[test]
    fn a_hard_defence_and_a_well_timed_trade_are_sigma() {
        let found = |idea, best: i32, second: i32| {
            let context = AnnotationContext {
                best_score_cp: best,
                played_score_cp: best,
                second_best_score_cp: Some(second),
                idea,
                is_best_move: true,
                ..Default::default()
            };
            (context.classify(), context.praise())
        };
        let (sigma, alpha) = (MoveAnnotation::Sigma, MoveAnnotation::Alpha);
        let holds = "A quiet move that holds. Everything else loses.";
        assert_eq!(found(Some(Idea::Quiet), -10, -420), (sigma, Some(holds)));
        // The same move where the king had to leave a check, or where less was at stake.
        let plain = "The only move that holds.";
        assert_eq!(found(None, -10, -420), (alpha, Some(plain)));
        assert_eq!(found(Some(Idea::Quiet), 40, -140).0, alpha);
        let moment = "The right moment to trade. Everything else is far worse.";
        assert_eq!(found(Some(Idea::Trade), 250, -100), (sigma, Some(moment)));
        assert_eq!(found(Some(Idea::Trade), 90, 0).0, MoveAnnotation::Best);
        let trade = "The only good move is this trade.";
        assert_eq!(found(Some(Idea::Trade), 150, -20), (alpha, Some(trade)));
        // Nothing is said about a trade that is as good as other moves.
        assert_eq!(
            found(Some(Idea::Trade), 30, 25),
            (MoveAnnotation::Best, None)
        );
        // Holding on in a lost game is not celebrated.
        assert_eq!(found(Some(Idea::Quiet), -300, -900).1, None);
    }

    #[test]
    fn a_sound_sacrifice_is_sigma_beside_a_move_as_good() {
        let sacrifice = |best: i32, played: i32, second: i32| {
            AnnotationContext {
                best_score_cp: best,
                played_score_cp: played,
                second_best_score_cp: Some(second),
                idea: Some(Idea::Sacrifice),
                ..Default::default()
            }
            .classify()
        };
        assert_eq!(sacrifice(307, 293, 293), MoveAnnotation::Sigma);
        // Far ahead it has to be as good as anything else, and not a queen thrown in.
        assert_eq!(sacrifice(689, 679, 675), MoveAnnotation::Sigma);
        assert_ne!(sacrifice(744, 687, 700), MoveAnnotation::Sigma);
        assert_ne!(sacrifice(2_000, 2_000, 1_900), MoveAnnotation::Sigma);
    }

    #[test]
    fn a_weaker_move_with_a_trap_in_it_is_tricky() {
        let tricky = AnnotationContext {
            best_score_cp: 40,
            played_score_cp: -50,
            trap_score_cp: Some(180),
            ..Default::default()
        };
        assert_eq!(tricky.classify(), MoveAnnotation::Tricky);
        assert_eq!(MoveAnnotation::Tricky.symbol(), "!?");
        let changed = |change: fn(&mut AnnotationContext)| {
            let mut context = tricky;
            change(&mut context);
            context.classify()
        };
        // Other replies have to cost the opponent something.
        for trap in [None, Some(-40), Some(20)] {
            let mut context = tricky;
            context.trap_score_cp = trap;
            assert_eq!(context.classify(), MoveAnnotation::Inaccuracy, "{trap:?}");
        }
        // With something that looks free, a smaller loss for the wrong answer is enough.
        let bait = changed(|c| {
            c.trap_score_cp = Some(40);
            c.offers_bait = true;
        });
        assert_eq!(bait, MoveAnnotation::Tricky);
        // A playable move is tricky as well, and the best one stays the best.
        assert_eq!(changed(|c| c.played_score_cp = 10), MoveAnnotation::Tricky);
        // Hope does not excuse what loses by force.
        assert_eq!(
            changed(|c| c.played_score_cp = -400),
            MoveAnnotation::Blunder
        );
        assert_eq!(changed(|c| c.played_score_cp = 40), MoveAnnotation::Best);
    }

    #[test]
    fn a_forced_move_is_never_blamed() {
        let forced = AnnotationContext {
            best_score_cp: 300,
            played_score_cp: -900,
            is_forced: true,
            ..Default::default()
        };
        assert_eq!(forced.classify(), MoveAnnotation::Forced);
        assert_eq!(MoveAnnotation::Forced.symbol(), "□");
    }

    #[test]
    fn a_piece_given_in_a_lost_position_is_not_sigma() {
        let sacrifice = |score: i32| {
            AnnotationContext {
                best_score_cp: score,
                played_score_cp: score,
                idea: Some(Idea::Sacrifice),
                is_best_move: true,
                ..Default::default()
            }
            .classify()
        };
        assert_eq!(sacrifice(80), MoveAnnotation::Sigma);
        assert_eq!(sacrifice(0), MoveAnnotation::Sigma);
        assert_eq!(sacrifice(-576), MoveAnnotation::Best);
    }

    #[test]
    fn large_eval_losses_receive_error_annotations() {
        let classify = |loss: i32| {
            AnnotationContext {
                best_score_cp: 0,
                played_score_cp: -loss,
                ..Default::default()
            }
            .classify()
        };
        assert_eq!(classify(90), MoveAnnotation::Inaccuracy);
        assert_eq!(classify(180), MoveAnnotation::Mistake);
        assert_eq!(classify(500), MoveAnnotation::Blunder);
    }

    #[test]
    fn known_opening_and_sound_novelty_are_distinct() {
        let book = AnnotationContext {
            move_in_opening_database: true,
            ..Default::default()
        };
        assert_eq!(book.classify(), MoveAnnotation::Book);

        let novelty = AnnotationContext {
            best_score_cp: 20,
            played_score_cp: 10,
            position_in_opening_database: true,
            ..Default::default()
        };
        assert_eq!(novelty.classify(), MoveAnnotation::Novelty);
    }
}
