//! Ways of playing that differ from plain Ateed.
//!
//! The search knows nothing about them. After it has found the best move, a
//! personality compares it with others, takes the one it likes best among those
//! that give away little, and has it searched once more on its own. Plain Ateed
//! never gets here.

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use position::{Color, Kind, Move, Position, Square};

use crate::looker::{Glance, Looker, distance, pressure};
use crate::picker::VALUES;
use crate::search::{Finding, MATE_IN_MAX};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Personality {
    /// The trickster: sets problems that are easy to get wrong.
    Jinn,
    /// The diamond: offers material when it is sound.
    Almas,
    /// The falcon: goes for the king at some risk.
    Shaheen,
    /// Peace: wants a draw, whether it is better or worse.
    Salam,
    /// The halo: quiet moves that carry a position without looking like it.
    Hala,
    /// The one ahead: settles its move before the opponent has moved.
    Sabik,
}

/// The option as interfaces see it. `Ateed` stands for no personality.
pub const OPTION: &str = "name Personality type combo default Ateed var Ateed var Jinn \
                          var Almas var Shaheen var Salam var Hala var Sabik";

/// Material that counts as an offer.
const OFFER: i32 = 200;
/// Moves that are compared with the best one.
const COMPARED: usize = 7;
/// Below this lead a peaceful player just plays the best move.
const CALM: i32 = 60;
/// The lead it is content with. A little more than nothing, as scores can be wrong.
const CONTENT: i32 = 15;
/// The most a move that was settled in advance may cost, all replies considered.
const SAFE: f64 = 45.0;
/// The reply that is most likely missed costs at most this much.
const MOST_SLIP: i32 = 500;

impl Personality {
    const ALL: [Self; 6] = [
        Self::Jinn,
        Self::Almas,
        Self::Shaheen,
        Self::Salam,
        Self::Hala,
        Self::Sabik,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        let named = |one: &Self| format!("{one:?}").eq_ignore_ascii_case(name.trim());
        Self::ALL.into_iter().find(named)
    }

    /// Centipawns it gives away for a move it likes.
    fn risk(self) -> i32 {
        match self {
            Self::Jinn => 45,
            Self::Almas => 150,
            Self::Shaheen => 120,
            Self::Hala => 35,
            Self::Salam | Self::Sabik => 0,
        }
    }

    /// Never a worse position than this for the sake of style, in centipawns, and the part of
    /// what is left above it that one move may give away, in quarters. Little gifts add up over
    /// a game, but a sacrifice is made once.
    fn floor(self) -> (i32, i32) {
        match self {
            Self::Almas | Self::Shaheen => (-130, 3),
            _ => (-70, 2),
        }
    }

    /// The lowest score that is worth the style.
    fn lowest(self, best: i32) -> i32 {
        if self == Self::Salam {
            // A lead is for giving away, but nothing more than that.
            return best.min(0);
        }
        let (floor, quarters) = self.floor();
        let spare = ((best - floor) * quarters / 4).max(0);
        // Who is far ahead can afford more.
        best - (self.risk() + (best - 300).clamp(0, 400) / 4).min(spare)
    }

    /// Whether a move that was searched on its own is still good enough.
    pub fn accepts(self, best: &Finding, held: &Finding) -> bool {
        let calmer = held.score.abs() < best.score.abs();
        held.score >= self.lowest(best.score) && (self != Self::Salam || calmer)
    }
}

/// A move that was settled before the opponent moved.
struct Premove {
    /// The position the opponent had to answer.
    before: Position,
    target: Target,
}

impl Premove {
    /// The move, if the opponent's reply left it possible.
    fn in_position(&self, position: &Position) -> Option<Move> {
        let replies = self.before.legal_moves();
        let followed = |&reply: &Move| self.before.play(reply, &mut ()).key() == position.key();
        if !replies.iter().any(followed) {
            return None;
        }
        let same = |mv: &Move| target(*mv) == self.target;
        position.legal_moves().iter().copied().find(same)
    }
}

/// What a premove is made of. Whether it captures depends on the reply.
type Target = (Square, Square, Option<Kind>);

fn target(mv: Move) -> Target {
    (mv.from(), mv.to(), mv.promotion())
}

/// A move that a personality would like to play.
pub struct Wish {
    pub mv: Move,
    pub reason: String,
}

/// Plays with a personality.
pub struct Performer {
    pub personality: Personality,
    looker: Looker,
    premove: Option<Premove>,
}

impl Performer {
    pub fn new(personality: Personality) -> Result<Self, String> {
        Ok(Self {
            personality,
            looker: Looker::new()?,
            premove: None,
        })
    }

    pub fn forget(&mut self) {
        self.looker.forget();
        self.premove = None;
    }

    /// The moves that deserve a comparison with the best one, or nothing when there is no choice
    /// to make. All of them are left to somebody whose taste says nothing about a move itself.
    pub fn candidates(
        &mut self,
        position: &Position,
        best: &Finding,
        stop: &AtomicBool,
    ) -> Vec<Move> {
        let personality = self.personality;
        // A forced end is played out.
        if best.score.abs() >= MATE_IN_MAX {
            return Vec::new();
        }
        let legal = position.legal_moves();
        if personality == Personality::Salam {
            let calm = best.score <= CALM;
            return if calm { Vec::new() } else { legal.to_vec() };
        }
        let lowest = personality.lowest(best.score);
        if lowest >= best.score {
            return Vec::new();
        }
        let look = self.looker.look(position, 5, 30_000, stop);
        let Some(top) = look.best() else {
            return Vec::new();
        };
        // A short look may be wrong about a sacrifice by a good part of what is offered.
        let blind = match personality {
            Personality::Almas | Personality::Shaheen => 250,
            _ => 60,
        };
        let mut ranked: Vec<(Move, i32)> = Vec::new();
        for &(mv, score) in &look.scores {
            let loss = (top - score).max(0);
            if mv == best.mv || loss > best.score - lowest + blind {
                continue;
            }
            let scene = Scene {
                position,
                next: position.play(mv, &mut ()),
                mv,
                loss,
                margin: 0,
                hidden: 0,
            };
            let appeal = match personality {
                Personality::Almas => scene.brilliance().0,
                Personality::Shaheen => scene.aggression().0,
                Personality::Hala => scene.aura().0,
                Personality::Jinn | Personality::Salam | Personality::Sabik => 1,
            };
            if appeal > 0 {
                ranked.push((mv, appeal - loss / 2));
            }
        }
        ranked.sort_by_key(|&(_, worth)| -worth);
        ranked.truncate(COMPARED - 1);
        if ranked.is_empty() {
            return Vec::new();
        }
        ranked.push((best.mv, 0));
        ranked.into_iter().map(|(mv, _)| mv).collect()
    }

    /// Another move than the best that it would rather play. `nodes` is what all
    /// short looks together may cost.
    pub fn choose(
        &mut self,
        position: &Position,
        best: &Finding,
        mut found: Vec<Finding>,
        nodes: u64,
        stop: &AtomicBool,
    ) -> Option<Wish> {
        // An interrupted comparison leaves older scores, which mean less.
        let deepest = found.iter().map(|finding| finding.depth).max()?;
        found.retain(|finding| finding.depth + 1 >= deepest);
        found.sort_by_key(|finding| -finding.score);
        let top = found.first()?.score;
        if self.personality == Personality::Salam {
            let mv = most_peaceful(position, &found);
            let reason = "the calmest way".to_owned();
            return (mv != best.mv).then_some(Wish { mv, reason });
        }
        let lowest = self.personality.lowest(top);
        found.retain(|finding| finding.score >= lowest);
        let margin = found.get(1).map_or(0, |second| top - second.score);
        let naive = self.looker.look(position, 2, 20_000, stop);
        let share = nodes / found.len().max(1) as u64;
        let mut choice = None;
        let mut highest = i32::MIN;
        for finding in &found {
            let scene = Scene {
                position,
                next: position.play(finding.mv, &mut ()),
                mv: finding.mv,
                loss: top - finding.score,
                margin,
                hidden: hidden(&naive, finding.mv),
            };
            let (appeal, reason) = match self.personality {
                Personality::Jinn => {
                    let slip = self.expected_slip(&scene.next, share, stop);
                    (2 * slip, format!("a natural reply costs {slip} on average"))
                }
                Personality::Almas => scene.brilliance(),
                Personality::Shaheen => scene.aggression(),
                Personality::Hala => scene.aura(),
                Personality::Salam | Personality::Sabik => return None,
            };
            let value = appeal - scene.loss;
            if value > highest {
                highest = value;
                let mv = finding.mv;
                choice = Some(Wish { mv, reason });
            }
        }
        choice.filter(|wish| wish.mv != best.mv)
    }

    /// What the opponent loses on average by a reply that looks good at first sight.
    fn expected_slip(&mut self, position: &Position, nodes: u64, stop: &AtomicBool) -> i32 {
        let first = self.looker.look(position, 1, u64::MAX, stop);
        let deeper = self.looker.look(position, 9, nodes.max(2_000), stop);
        let (Some(tempting), Some(best)) = (first.best(), deeper.best()) else {
            return 0;
        };
        let (mut sum, mut weights) = (0.0, 0.0);
        for &(mv, score) in &deeper.scores {
            let looks = first.of(mv).unwrap_or(tempting - MOST_SLIP);
            let weight = (f64::from(looks - tempting) / 50.0).exp();
            sum += weight * f64::from((best - score).min(MOST_SLIP));
            weights += weight;
        }
        if weights > 0.0 {
            (sum / weights) as i32
        } else {
            0
        }
    }

    /// The move that was settled for this position, if it can be played.
    pub fn premove(&mut self, position: &Position) -> Option<Move> {
        self.premove.take()?.in_position(position)
    }

    /// Settles the answer to whatever the opponent plays in `before`: the move
    /// that does the least harm if things go badly.
    pub fn settle(&mut self, before: &Position, nodes: u64, until: Instant, stop: &AtomicBool) {
        let replies = self.looker.look(before, 5, 20_000, stop);
        let Some(expected) = replies.best() else {
            return;
        };
        let mut replies = replies.scores;
        replies.sort_by_key(|&(_, score)| -score);
        let share = (nodes / replies.len() as u64).max(1_500);
        let mut plans: Vec<(Target, Harm)> = Vec::new();
        let mut looked_at = Harm::default();
        for (reply, score) in replies {
            let position = before.play(reply, &mut ());
            let weight = (f64::from(score - expected) / 60.0).exp().max(0.01);
            let answers = self.looker.look(&position, 6, share, stop);
            let Some(best) = answers.best() else {
                continue;
            };
            for &(mv, score) in &answers.scores {
                let loss = f64::from((best - score).min(MOST_SLIP * 2));
                match plans.iter_mut().find(|(plan, _)| *plan == target(mv)) {
                    Some((_, harm)) => harm.add(weight, loss),
                    None => {
                        let mut harm = Harm::default();
                        harm.add(weight, loss);
                        plans.push((target(mv), harm));
                    }
                }
            }
            looked_at.add(weight, 0.0);
            if Instant::now() >= until || stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
        }
        let danger = |harm: &Harm| harm.danger(looked_at.weight);
        let safest = plans
            .iter()
            .filter(|(_, harm)| danger(harm) <= SAFE)
            .min_by(|(_, one), (_, other)| danger(one).total_cmp(&danger(other)));
        self.premove = safest.map(|&(target, _)| Premove {
            before: *before,
            target,
        });
    }
}

/// What a premove costs over all replies.
#[derive(Default)]
struct Harm {
    weight: f64,
    sum: f64,
    worst: f64,
}

impl Harm {
    fn add(&mut self, weight: f64, loss: f64) {
        self.weight += weight;
        self.sum += weight * loss;
        // Unlikely replies count, as a blunder cannot be taken back.
        self.worst = self.worst.max(loss * (4.0 * weight).min(1.0));
    }

    /// Lower is safer. A premove that some replies make impossible is lost then,
    /// which is a pity but no harm.
    fn danger(&self, all: f64) -> f64 {
        const MISSED: f64 = 100.0;
        (self.sum + (all - self.weight).max(0.0) * MISSED) / all.max(1e-9) + 0.5 * self.worst
    }
}

/// How much worse than the best a move looks at first sight.
fn hidden(naive: &Glance, mv: Move) -> i32 {
    let looks = naive.best().zip(naive.of(mv));
    looks.map_or(0, |(best, score)| (best - score).clamp(0, 300))
}

/// The move that leaves the smallest lead. Exchanges are welcome on the way.
fn most_peaceful(position: &Position, found: &[Finding]) -> Move {
    let best = found.first().map_or(0, |finding| finding.score);
    let unrest = |finding: &Finding| {
        let score = finding.score;
        // Being worse is no way to a draw, unless everything is.
        let distance = if score < CONTENT && score < best {
            4 * (CONTENT - score)
        } else {
            (score - CONTENT).abs()
        };
        distance - 15 * i32::from(position.captured(finding.mv).is_some())
    };
    let calmest = found.iter().min_by_key(|finding| unrest(finding));
    calmest.map_or(Move::NONE, |finding| finding.mv)
}

/// A move with everything a personality may like about it.
struct Scene<'a> {
    position: &'a Position,
    next: Position,
    mv: Move,
    /// Compared with the best move.
    loss: i32,
    /// Of the best move over the second.
    margin: i32,
    hidden: i32,
}

impl Scene<'_> {
    fn us(&self) -> Color {
        self.position.side()
    }

    /// Material the opponent can win after this move, beyond what it captured.
    fn offered(&self) -> i32 {
        let replies = self.next.legal_moves();
        let captures = replies.iter().filter(|mv| mv.is_capture());
        let wins = |capture: &Move, gain: i32| self.next.exchange_gains(*capture, gain, &VALUES);
        let lost = captures
            .map(|capture| {
                [900, 700, 500, 300, OFFER]
                    .into_iter()
                    .find(|&gain| wins(capture, gain))
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        let captured = self.position.captured(self.mv);
        lost - captured.map_or(0, |kind| VALUES[kind.index()])
    }

    fn brilliance(&self) -> (i32, String) {
        let offered = self.offered();
        if offered < OFFER {
            // Until there is something to offer, the position stays rich.
            return (0, String::new());
        }
        let appeal = 90 + offered / 5 + self.hidden / 4 + self.only().min(40);
        (appeal, format!("offers {offered}"))
    }

    /// How clearly this is the only good move.
    fn only(&self) -> i32 {
        if self.loss == 0 { self.margin } else { 0 }
    }

    fn aggression(&self) -> (i32, String) {
        let us = self.us();
        let gained = pressure(&self.next, us) - pressure(self.position, us);
        let offered = self.offered().max(0);
        let king = self.position.king(!us);
        let approach = distance(self.mv.from(), king) - distance(self.mv.to(), king);
        let mover = self
            .position
            .piece_on(self.mv.from())
            .map(|piece| piece.kind());
        let traded = self.position.captured(self.mv) == mover && mover != Some(Kind::Pawn);
        let mut appeal = 7 * gained + offered / 4 + 4 * approach;
        appeal += if self.next.in_check() { 20 } else { 0 };
        appeal -= if traded { 50 } else { 0 };
        (appeal, format!("pressure on the king {gained:+}"))
    }

    fn aura(&self) -> (i32, String) {
        let loud = self.mv.is_noisy() || self.next.in_check() || self.offered() >= OFFER;
        if loud {
            return (0, String::new());
        }
        let us = self.us();
        let step = distance(self.mv.from(), self.mv.to());
        let small = if step <= 2 { 12 } else { 0 };
        let rank = |square: Square| match us {
            Color::White => square.rank() as i32,
            Color::Black => 7 - square.rank() as i32,
        };
        let back = if rank(self.mv.to()) <= rank(self.mv.from()) {
            8
        } else {
            0
        };
        let appeal = 10 + self.hidden / 3 + self.only().min(120) / 2 + small + back;
        (appeal, format!("looks {} worse than it is", self.hidden))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(fen: &str) -> Position {
        Position::from_fen(fen).unwrap()
    }

    fn scene<'a>(position: &'a Position, name: &str) -> Scene<'a> {
        let mv = position.parse_move(name).unwrap();
        Scene {
            position,
            next: position.play(mv, &mut ()),
            mv,
            loss: 0,
            margin: 0,
            hidden: 0,
        }
    }

    fn finding(position: &Position, name: &str, score: i32) -> Finding {
        let mv = position.parse_move(name).unwrap();
        Finding {
            mv,
            score,
            depth: 9,
            deepest: 9,
            line: vec![mv],
        }
    }

    #[test]
    fn the_option_names_every_personality() {
        for one in Personality::ALL {
            let name = format!("{one:?}");
            assert!(OPTION.contains(&format!(" var {name}")), "{name}");
            assert_eq!(Personality::parse(&name.to_lowercase()), Some(one));
        }
        assert_eq!(OPTION.matches(" var ").count(), Personality::ALL.len() + 1);
        assert_eq!(Personality::parse("Ateed"), None);
        assert_eq!(Personality::parse("nobody"), None);
    }

    #[test]
    fn a_sacrifice_is_an_offer_and_an_exchange_is_not() {
        // The Greek gift: a bishop for a pawn in front of the king.
        let gift = position("r1bq1rk1/pppnbppp/4p3/3pP3/3P4/2NB1N2/PPP2PPP/R1BQK2R w KQ - 0 8");
        let bishop = scene(&gift, "d3h7");
        assert!(bishop.offered() >= OFFER);
        assert!(bishop.brilliance().0 > scene(&gift, "e1g1").brilliance().0);
        assert!(bishop.aggression().0 > scene(&gift, "a2a3").aggression().0);
        assert_eq!(bishop.aura().0, 0);
        let even = position("4k3/8/2p5/3n4/8/2N5/8/4K3 w - - 0 1");
        assert!(scene(&even, "c3d5").offered() < OFFER);
    }

    #[test]
    fn an_aura_is_quiet() {
        let middle = position("r1bq1rk1/pppnbppp/4p3/3pP3/3P4/2NB1N2/PPP2PPP/R1BQK2R w KQ - 0 8");
        let mut quiet = scene(&middle, "a2a3");
        let plain = quiet.aura().0;
        assert!(plain > 0);
        quiet.hidden = 150;
        quiet.margin = 80;
        assert!(quiet.aura().0 > plain);
    }

    #[test]
    fn peace_is_the_smallest_difference_on_the_right_side() {
        let start = position(position::STARTPOS);
        let of = |scores: [i32; 3]| {
            let names = ["e2e4", "d2d4", "a2a3"];
            let found: Vec<_> = names
                .iter()
                .zip(scores)
                .map(|(name, score)| finding(&start, name, score))
                .collect();
            let mv = most_peaceful(&start, &found);
            found.iter().position(|finding| finding.mv == mv)
        };
        assert_eq!(of([400, 90, 15]), Some(2));
        assert_eq!(of([40, 12, -10]), Some(1));
        assert_eq!(of([-50, -80, -300]), Some(0));
        // Winning by force is not what it came for.
        assert_eq!(of([MATE_IN_MAX + 5, 500, 200]), Some(2));
    }

    #[test]
    fn a_premove_is_played_only_after_a_reply_that_allows_it() {
        let start = position(position::STARTPOS);
        let play = |from: &Position, name: &str| {
            let mv = from.parse_move(name).unwrap();
            from.play(mv, &mut ())
        };
        let before = play(&start, "e2e4");
        let taking = position("rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2");
        let premove = Premove {
            before,
            target: target(taking.parse_move("e4d5").unwrap()),
        };
        let allowed = play(&before, "d7d5");
        assert_eq!(premove.in_position(&allowed), allowed.parse_move("e4d5"));
        assert_eq!(premove.in_position(&play(&before, "e7e5")), None);
        // A position that did not follow from this one.
        assert_eq!(premove.in_position(&start), None);
    }

    #[test]
    fn a_safe_premove_beats_one_that_can_go_badly_wrong() {
        let harm = |losses: [(f64, f64); 3]| {
            let mut harm = Harm::default();
            for (weight, loss) in losses {
                harm.add(weight, loss);
            }
            harm.danger(2.0)
        };
        let steady = harm([(1.0, 20.0), (0.5, 30.0), (0.5, 25.0)]);
        let gamble = harm([(1.0, 0.0), (0.5, 0.0), (0.5, 600.0)]);
        assert!(steady < gamble);
    }

    #[test]
    fn a_move_that_does_not_hold_is_not_played() {
        let start = position(position::STARTPOS);
        let held = |one: Personality, best: i32, score: i32| {
            let of = |score| finding(&start, "e2e4", score);
            one.accepts(&of(best), &of(score))
        };
        assert!(held(Personality::Shaheen, 50, 0));
        assert!(!held(Personality::Shaheen, -130, -131));
        assert!(!held(Personality::Shaheen, 50, -90));
        assert!(!held(Personality::Hala, 20, -20));
        // Style is no reason to lose, and a lead allows more of it.
        assert!(!held(Personality::Shaheen, -40, -120));
        assert!(held(Personality::Almas, 20, -90));
        assert!(held(Personality::Hala, 700, 580));
        assert!(held(Personality::Salam, 300, 5));
        assert!(!held(Personality::Salam, 300, -40));
        assert!(!held(Personality::Salam, 10, 90));
    }

    #[test]
    fn every_personality_takes_one_of_the_moves_and_settles_a_legal_one() {
        let middle = position("r1bq1rk1/pppnbppp/4p3/3pP3/3P4/2NB1N2/PPP2PPP/R1BQK2R w KQ - 0 8");
        let found: Vec<_> = [("e1g1", 90), ("d3h7", 80), ("a2a3", 60), ("c3d5", -400)]
            .into_iter()
            .map(|(name, score)| finding(&middle, name, score))
            .collect();
        let stop = AtomicBool::new(false);
        for one in Personality::ALL {
            let mut performer = Performer::new(one).unwrap();
            let wish = performer.choose(&middle, &found[0], found.clone(), 8_000, &stop);
            let lost = wish.is_some_and(|wish| wish.mv == found[3].mv);
            let candidates = performer.candidates(&middle, &found[0], &stop);
            let compares = candidates.is_empty() || candidates.contains(&found[0].mv);
            assert!(compares, "{one:?} leaves out the best move");
            assert_eq!(candidates.is_empty(), one == Personality::Sabik, "{one:?}");
            assert!(!lost, "{one:?} gives away a piece");
        }
        // The nodes end it. A slow computer needs the time.
        let late = Instant::now() + std::time::Duration::from_secs(60);
        let forced = position("7k/8/8/8/8/8/5PPq/5RK1 w - - 0 1");
        assert_eq!(forced.legal_moves().iter().count(), 1);
        for (before, settles) in [(&middle, false), (&forced, true)] {
            let mut performer = Performer::new(Personality::Sabik).unwrap();
            performer.settle(before, 30_000, late, &stop);
            let Some(settled) = performer.premove.take() else {
                assert!(!settles, "the only move has a best answer");
                continue;
            };
            let possible = before.legal_moves().iter().any(|&reply| {
                let next = before.play(reply, &mut ());
                settled.in_position(&next).is_some()
            });
            assert!(possible);
        }
    }
}
