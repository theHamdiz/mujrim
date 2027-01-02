//! A small synthesizer. It plays notes while they are heard, so a piece takes no memory however
//! long it is.

use std::f32::consts::TAU;

pub const RATE: u32 = 44_100;
/// Filters and slow changes are worked out once for this many samples.
const STEP: usize = 16;
/// Notes at one time. More than any piece here needs.
const MOST_VOICES: usize = 64;
const MOST_COPIES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wave {
    Sine,
    Triangle,
    Saw,
    /// A square that is high for this part of each turn.
    Pulse(f32),
    Noise,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pass {
    Low,
    Band,
    High,
}

/// How an instrument sounds. Times are in seconds.
#[derive(Clone, Copy, Debug)]
pub struct Patch {
    pub wave: Wave,
    /// Copies of the tone beside each other, and how far apart the outer ones are, in semitones.
    pub copies: u8,
    pub spread: f32,
    /// A sine an octave below.
    pub sub: f32,
    /// A second tone that bends the first: its pitch beside it, how much, and how fast it goes.
    pub bend: (f32, f32, f32),
    /// The tone begins this many semitones higher and falls within this time.
    pub falls: (f32, f32),
    /// Noise at the beginning of each note, and how fast it goes.
    pub breath: (f32, f32),
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub pass: Pass,
    /// Where the filter stands, how many octaves the note opens it, and how fast it closes again.
    pub cut: f32,
    pub opens: f32,
    pub closes: f32,
    /// From 0 to 1.
    pub rings: f32,
    pub vibrato: f32,
    pub gain: f32,
    /// How much goes into the echo and into the room.
    pub echo: f32,
    pub room: f32,
    /// Whether it makes way for the big drum.
    pub ducks: bool,
}

impl Patch {
    pub const PLAIN: Self = Self {
        wave: Wave::Sine,
        copies: 1,
        spread: 0.0,
        sub: 0.0,
        bend: (1.0, 0.0, 1.0),
        falls: (0.0, 1.0),
        breath: (0.0, 1.0),
        attack: 0.003,
        decay: 0.3,
        sustain: 0.0,
        release: 0.05,
        pass: Pass::Low,
        cut: 16_000.0,
        opens: 0.0,
        closes: 0.1,
        rings: 0.1,
        vibrato: 0.0,
        gain: 0.5,
        echo: 0.0,
        room: 0.0,
        ducks: false,
    };
}

#[derive(Clone, Copy, Debug)]
pub struct Note {
    pub patch: &'static Patch,
    /// When it begins and how long it is held, in sixteenths of the bar.
    pub at: f32,
    pub length: f32,
    /// 69 is the A of 440 hertz, and each semitone is one.
    pub pitch: f32,
    pub loud: f32,
    /// From -1 on the left to 1 on the right.
    pub side: f32,
    /// Whether the others make way for it.
    pub pushes: bool,
}

/// Numbers that look random and are the same each time.
#[derive(Clone, Debug)]
pub struct Dice(u32);

impl Dice {
    pub const fn new(seed: u32) -> Self {
        Self(seed | 1)
    }

    fn roll(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// From -1 to 1.
    pub fn noise(&mut self) -> f32 {
        self.roll() as i32 as f32 / 2_147_483_648.0
    }

    pub fn below(&mut self, count: usize) -> usize {
        (self.roll() >> 8) as usize % count.max(1)
    }

    pub fn chance(&mut self, part: f32) -> bool {
        self.noise() * 0.5 + 0.5 < part
    }
}

/// Lets through what is below, around or above a pitch.
#[derive(Clone, Copy, Debug, Default)]
struct Filter {
    first: f32,
    second: f32,
    a: [f32; 3],
    k: f32,
}

impl Filter {
    fn set(&mut self, cut: f32, rings: f32) {
        let cut = cut.clamp(20.0, RATE as f32 * 0.45);
        let g = (TAU * 0.5 * cut / RATE as f32).tan();
        self.k = 2.0 - 1.9 * rings;
        let a = 1.0 / (1.0 + g * (g + self.k));
        self.a = [a, g * a, g * g * a];
    }

    fn pass(&mut self, sample: f32, pass: Pass) -> f32 {
        let [a1, a2, a3] = self.a;
        let v3 = sample - self.second;
        let band = a1 * self.first + a2 * v3;
        let low = self.second + a2 * self.first + a3 * v3;
        self.first = 2.0 * band - self.first;
        self.second = 2.0 * low - self.second;
        match pass {
            Pass::Low => low,
            Pass::Band => band * self.k,
            Pass::High => sample - self.k * band - low,
        }
    }
}

/// The sine of a part of a turn, right to a thousandth.
fn sine(turns: f32) -> f32 {
    let x = turns - turns.floor() - 0.5;
    let rough = x * (16.0 * x.abs() - 8.0);
    rough * (0.775 + 0.225 * rough.abs())
}

/// Rounds the corner of a saw or a square, which would whistle otherwise.
fn corner(phase: f32, step: f32) -> f32 {
    if phase < step {
        let t = phase / step;
        t + t - t * t - 1.0
    } else if phase > 1.0 - step {
        let t = (phase - 1.0) / step;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

/// A few samples, left and right.
type Block = [[f32; 2]; STEP];

struct Voice {
    patch: &'static Patch,
    hertz: f32,
    loud: f32,
    sides: [f32; 2],
    /// Samples until the key goes up.
    held: u32,
    age: u32,
    level: f32,
    filters: [Filter; 2],
    phases: [f32; MOST_COPIES],
    sub: f32,
    bend: f32,
}

impl Voice {
    fn new(note: &Note, sixteenth: f32, dice: &mut Dice) -> Self {
        let side = note.side.clamp(-1.0, 1.0) * 0.7;
        Self {
            patch: note.patch,
            hertz: 440.0 * 2f32.powf((note.pitch - 69.0) / 12.0),
            loud: note.loud * note.patch.gain,
            sides: [1.0 - side.max(0.0), 1.0 + side.min(0.0)],
            held: (note.length * sixteenth).max(1.0) as u32,
            age: 0,
            level: 0.0,
            filters: [Filter::default(); 2],
            // Copies that begin together would sound like one until they drift apart.
            phases: if note.patch.copies > 1 {
                std::array::from_fn(|_| dice.noise() * 0.5 + 0.5)
            } else {
                [0.0; MOST_COPIES]
            },
            sub: 0.0,
            bend: 0.0,
        }
    }

    /// The level of the note now, and whether it is over.
    fn envelope(&self, seconds: f32) -> (f32, bool) {
        let patch = self.patch;
        let shape = |t: f32| {
            let rising = (t / patch.attack.max(0.000_5)).min(1.0);
            let after = (t - patch.attack).max(0.0);
            rising * (patch.sustain + (1.0 - patch.sustain) * (-after / patch.decay).exp())
        };
        let held = self.held as f32 / RATE as f32;
        if seconds <= held {
            let level = shape(seconds);
            return (level, patch.sustain == 0.0 && seconds > patch.decay * 6.0);
        }
        let level = shape(held) * (-(seconds - held) / patch.release).exp();
        (level, level < 0.002)
    }

    /// Adds the next samples to `heard`. Says whether the note goes on.
    fn play(&mut self, heard: &mut Block, dice: &mut Dice) -> bool {
        let patch = self.patch;
        let seconds = self.age as f32 / RATE as f32;
        let (level, over) = self.envelope(seconds);
        if over {
            return false;
        }
        self.age += STEP as u32;
        let (before, rise) = (self.level, (level - self.level) / STEP as f32);
        self.level = level;
        let cut = patch.cut * 2f32.powf(patch.opens * (-seconds / patch.closes).exp());
        for filter in &mut self.filters {
            filter.set(cut, patch.rings);
        }
        let falls = patch.falls.0 * (-seconds / patch.falls.1).exp();
        let trembles = patch.vibrato * (seconds * 4.0).min(1.0) * sine(5.3 * seconds);
        let bent = patch.bend.1 * (-seconds / patch.bend.2).exp();
        let breath = patch.breath.0 * (-seconds / patch.breath.1).exp();
        let copies = usize::from(patch.copies).clamp(1, MOST_COPIES);
        let share = 1.0 / (copies as f32).sqrt();
        let middle = self.hertz * 2f32.powf((falls + trembles) / 12.0) / RATE as f32;
        let mut tones = [[0.0; 2]; STEP];
        let mut bends = [0.0; STEP];
        if bent > 0.0 {
            for bend in &mut bends {
                self.bend = (self.bend + middle * patch.bend.0).fract();
                *bend = bent * sine(self.bend);
            }
        }
        for (copy, turn) in self.phases.iter_mut().enumerate().take(copies) {
            // The copies stand from left to right.
            let place = if copies > 1 {
                copy as f32 / (copies - 1) as f32
            } else {
                0.5
            };
            let apart = patch.spread * (place * 2.0 - 1.0);
            let step = (middle * 2f32.powf(apart / 12.0)).min(0.45);
            let sides = [share * (1.0 - 0.7 * place), share * (0.3 + 0.7 * place)];
            let mut phase = *turn;
            for (tone, bend) in tones.iter_mut().zip(bends) {
                phase += step;
                if phase >= 1.0 {
                    phase -= 1.0;
                }
                let sample = match patch.wave {
                    Wave::Sine => sine(phase + bend),
                    Wave::Triangle => 4.0 * (phase - 0.5).abs() - 1.0,
                    Wave::Saw => 2.0 * phase - 1.0 - corner(phase, step),
                    Wave::Pulse(part) => {
                        let high = if phase < part { 1.0 } else { -1.0 };
                        let end = (phase + 1.0 - part).fract();
                        high + corner(phase, step) - corner(end, step) - (2.0 * part - 1.0)
                    }
                    Wave::Noise => dice.noise(),
                };
                tone[0] += sample * sides[0];
                tone[1] += sample * sides[1];
            }
            *turn = phase;
        }
        for (at, (tone, heard)) in tones.into_iter().zip(heard).enumerate() {
            let mut both = 0.0;
            if patch.sub > 0.0 {
                self.sub = (self.sub + middle * 0.5).fract();
                both += patch.sub * sine(self.sub);
            }
            if breath > 0.001 {
                both += breath * dice.noise();
            }
            let gain = self.loud * (before + rise * at as f32);
            for side in 0..2 {
                let sample = self.filters[side].pass(tone[side] + both, patch.pass);
                heard[side] += sample * gain * self.sides[side];
            }
        }
        true
    }
}

/// An echo that goes from one side to the other.
struct Echo {
    kept: Vec<[f32; 2]>,
    at: usize,
    dull: [f32; 2],
}

impl Echo {
    fn new(samples: usize) -> Self {
        Self {
            kept: vec![[0.0; 2]; samples.max(1)],
            at: 0,
            dull: [0.0; 2],
        }
    }

    fn next(&mut self, sample: [f32; 2]) -> [f32; 2] {
        let heard = self.kept[self.at];
        for (dull, heard) in self.dull.iter_mut().zip(heard) {
            *dull += 0.35 * (heard - *dull);
        }
        let middle = (sample[0] + sample[1]) * 0.5;
        self.kept[self.at] = [
            middle + self.dull[1] * 0.42,
            self.dull[0] * 0.42 + middle * 0.2,
        ];
        self.at = (self.at + 1) % self.kept.len();
        heard
    }
}

/// The walls of a hall: eight delays that feed each other.
struct Room {
    lines: [Vec<f32>; 8],
    at: [usize; 8],
    dull: [f32; 8],
}

impl Room {
    /// Lengths without a common factor, so that no tone stands out.
    const LENGTHS: [usize; 8] = [1_031, 1_327, 1_523, 1_801, 2_053, 2_389, 2_713, 3_089];
    const KEEPS: f32 = 0.84;

    fn new() -> Self {
        Self {
            lines: Self::LENGTHS.map(|length| vec![0.0; length]),
            at: [0; 8],
            dull: [0.0; 8],
        }
    }

    fn next(&mut self, sample: [f32; 2]) -> [f32; 2] {
        let mut heard = [0.0; 8];
        for (line, heard) in heard.iter_mut().enumerate() {
            let out = self.lines[line][self.at[line]];
            self.dull[line] += 0.5 * (out - self.dull[line]);
            *heard = self.dull[line];
        }
        let shared = heard.iter().sum::<f32>() * 0.25;
        for line in 0..8 {
            let into = sample[line % 2] * 0.35 + (heard[line] - shared) * Self::KEEPS;
            self.lines[line][self.at[line]] = into;
            self.at[line] = (self.at[line] + 1) % self.lines[line].len();
        }
        [
            heard[0] + heard[2] + heard[4] + heard[6],
            heard[1] + heard[3] + heard[5] + heard[7],
        ]
    }
}

/// A piece of music: what is played in each bar.
pub trait Piece {
    /// Quarters in a minute.
    const TEMPO: f32;
    /// How much later every second sixteenth comes, from 0 to 1.
    const SWING: f32 = 0.0;
    /// How loud it is beside the others.
    const GAIN: f32 = 1.0;

    /// Adds the notes of a bar. Bars count from 0 and never end.
    fn bar(bar: u32, dice: &mut Dice, notes: &mut Vec<Note>);
}

/// Plays a piece without end, left and right in turn.
pub struct Player {
    write: fn(u32, &mut Dice, &mut Vec<Note>),
    swing: f32,
    gain: f32,
    /// Samples in a sixteenth.
    sixteenth: f32,
    bar: u32,
    /// Samples since the bar began, and how long it is.
    at: u32,
    length: u32,
    notes: Vec<Note>,
    played: usize,
    voices: Vec<Voice>,
    dice: Dice,
    echo: Echo,
    room: Room,
    duck: f32,
    block: Block,
    /// Which sample of the block is heard next, counting both sides.
    heard: usize,
}

impl Player {
    pub fn new<P: Piece>() -> Self {
        let sixteenth = RATE as f32 * 15.0 / P::TEMPO;
        let mut player = Self {
            write: P::bar,
            swing: P::SWING,
            gain: P::GAIN,
            sixteenth,
            bar: 0,
            at: 0,
            // Whole blocks, so that a bar begins with one.
            length: (sixteenth * 16.0) as u32 / STEP as u32 * STEP as u32,
            notes: Vec::with_capacity(96),
            played: 0,
            voices: Vec::with_capacity(MOST_VOICES),
            dice: Dice::new(0x2545_f491),
            echo: Echo::new((sixteenth * 3.0) as usize),
            room: Room::new(),
            duck: 1.0,
            block: [[0.0; 2]; STEP],
            heard: 2 * STEP,
        };
        player.begin_bar();
        player
    }

    fn begin_bar(&mut self) {
        self.notes.clear();
        (self.write)(self.bar, &mut self.dice, &mut self.notes);
        for note in &mut self.notes {
            if note.at as u32 % 2 == 1 {
                note.at += self.swing;
            }
        }
        self.notes.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.played = 0;
        self.at = 0;
    }

    fn next_block(&mut self) {
        if self.at >= self.length {
            self.bar = self.bar.wrapping_add(1);
            self.begin_bar();
        }
        while let Some(note) = self.notes.get(self.played) {
            if note.at * self.sixteenth > self.at as f32 {
                break;
            }
            if note.pushes {
                self.duck = 0.0;
            }
            if self.voices.len() < MOST_VOICES {
                let voice = Voice::new(note, self.sixteenth, &mut self.dice);
                self.voices.push(voice);
            }
            self.played += 1;
        }
        self.at += STEP as u32;
        // Comes back within a third of a second.
        self.duck += (1.0 - self.duck) * 0.003_5;
        let way = 0.25 + 0.75 * self.duck;
        let quiet = [[0.0; 2]; STEP];
        let (mut plain, mut echoed, mut hall) = (quiet, quiet, quiet);
        let dice = &mut self.dice;
        self.voices.retain_mut(|voice| {
            let mut heard = quiet;
            let goes_on = voice.play(&mut heard, dice);
            let patch = voice.patch;
            let level = if patch.ducks { way } else { 1.0 };
            for (at, samples) in heard.into_iter().enumerate() {
                for (side, sample) in samples.into_iter().enumerate() {
                    plain[at][side] += sample * level;
                    echoed[at][side] += sample * level * patch.echo;
                    hall[at][side] += sample * level * patch.room;
                }
            }
            goes_on
        });
        for (at, block) in self.block.iter_mut().enumerate() {
            let echo = self.echo.next(echoed[at]);
            let into = [0, 1].map(|side| hall[at][side] + echo[side] * 0.2);
            let room = self.room.next(into);
            // Loud moments are rounded off and not cut.
            *block = [0, 1].map(|side| {
                ((plain[at][side] + echo[side] + room[side]) * self.gain).tanh() * 0.95
            });
        }
        self.heard = 0;
    }
}

impl Iterator for Player {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.heard == 2 * STEP {
            self.next_block();
        }
        let sample = self.block[self.heard / 2][self.heard % 2];
        self.heard += 1;
        Some(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TONE: Patch = Patch {
        sustain: 1.0,
        ..Patch::PLAIN
    };

    struct OneTone;

    impl Piece for OneTone {
        const TEMPO: f32 = 120.0;

        fn bar(bar: u32, _: &mut Dice, notes: &mut Vec<Note>) {
            if bar == 0 {
                notes.push(Note {
                    patch: &TONE,
                    at: 4.0,
                    length: 8.0,
                    pitch: 69.0,
                    loud: 1.0,
                    side: 0.0,
                    pushes: false,
                });
            }
        }
    }

    #[test]
    fn a_note_has_its_pitch_its_time_and_its_end() {
        let left: Vec<f32> = Player::new::<OneTone>()
            .step_by(2)
            .take(2 * RATE as usize)
            .collect();
        let half = RATE as usize / 2;
        assert!(left[..half].iter().all(|sample| *sample == 0.0));
        let second = &left[half..half + RATE as usize];
        let turns = second
            .windows(2)
            .filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0)
            .count();
        assert!((438..=441).contains(&turns), "{turns}");
        let end = &left[left.len() - 1_000..];
        assert!(end.iter().all(|sample| sample.abs() < 0.001));
    }

    #[test]
    fn a_saw_has_no_jumps_that_whistle() {
        // What is above half the rate comes back below as a tone that belongs to nothing.
        let step = 3_000.0 / RATE as f32;
        let mut phase = 0.0f32;
        let largest = (0..1_000)
            .map(|_| {
                let before = 2.0 * phase - 1.0 - corner(phase, step);
                phase = (phase + step).fract();
                (2.0 * phase - 1.0 - corner(phase, step) - before).abs()
            })
            .fold(0.0, f32::max);
        assert!(largest < 1.9, "{largest}");
    }

    #[test]
    fn filters_keep_their_side() {
        let loud = |pass, hertz: f32| {
            let mut filter = Filter::default();
            filter.set(1_000.0, 0.1);
            (0..4_000)
                .map(|at| filter.pass((TAU * hertz * at as f32 / RATE as f32).sin(), pass))
                .skip(2_000)
                .fold(0.0f32, |most, sample| most.max(sample.abs()))
        };
        assert!(loud(Pass::Low, 100.0) > 0.9 && loud(Pass::Low, 8_000.0) < 0.05);
        assert!(loud(Pass::High, 8_000.0) > 0.9 && loud(Pass::High, 100.0) < 0.05);
        assert!(loud(Pass::Band, 1_000.0) > 0.9 && loud(Pass::Band, 100.0) < 0.3);
    }

    #[test]
    fn the_room_falls_silent() {
        let mut room = Room::new();
        room.next([1.0, 1.0]);
        let loudest = |room: &mut Room| {
            (0..RATE)
                .map(|_| room.next([0.0; 2])[0].abs())
                .fold(0.0, f32::max)
        };
        assert!(loudest(&mut room) > 0.01);
        loudest(&mut room);
        assert!(loudest(&mut room) < 0.001);
    }
}
