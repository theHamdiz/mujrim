//! The pieces, all written for this app.

use super::synth::{Dice, Note, Pass, Patch, Piece, Wave};

const PLAIN: Patch = Patch::PLAIN;

static KICK: Patch = Patch {
    falls: (30.0, 0.028),
    decay: 0.16,
    breath: (0.25, 0.004),
    gain: 0.85,
    ..PLAIN
};
static SNARE: Patch = Patch {
    wave: Wave::Triangle,
    falls: (7.0, 0.02),
    breath: (1.3, 0.11),
    decay: 0.12,
    cut: 9_000.0,
    gain: 0.34,
    room: 0.12,
    ..PLAIN
};
static CLAP: Patch = Patch {
    wave: Wave::Noise,
    attack: 0.006,
    decay: 0.09,
    pass: Pass::Band,
    cut: 1_500.0,
    rings: 0.35,
    gain: 0.9,
    room: 0.2,
    ..PLAIN
};
static HAT: Patch = Patch {
    wave: Wave::Noise,
    attack: 0.001,
    decay: 0.028,
    pass: Pass::High,
    cut: 8_500.0,
    gain: 0.23,
    ..PLAIN
};
static OPEN_HAT: Patch = Patch {
    decay: 0.11,
    gain: 0.20,
    ..HAT
};
static CRASH: Patch = Patch {
    decay: 0.9,
    cut: 5_500.0,
    gain: 0.15,
    room: 0.25,
    ..HAT
};
/// Noise that rises before something begins.
static RISE: Patch = Patch {
    wave: Wave::Noise,
    attack: 3.0,
    decay: 1.0,
    sustain: 1.0,
    release: 0.05,
    pass: Pass::Band,
    cut: 2_400.0,
    rings: 0.4,
    gain: 0.10,
    room: 0.3,
    ..PLAIN
};
static BASS: Patch = Patch {
    wave: Wave::Saw,
    copies: 2,
    spread: 0.06,
    decay: 0.25,
    sustain: 0.35,
    cut: 360.0,
    opens: 2.4,
    closes: 0.09,
    rings: 0.35,
    gain: 0.37,
    ducks: true,
    ..PLAIN
};
static ARP: Patch = Patch {
    wave: Wave::Saw,
    copies: 2,
    spread: 0.10,
    decay: 0.14,
    cut: 1_400.0,
    opens: 2.6,
    closes: 0.07,
    rings: 0.3,
    gain: 0.19,
    echo: 0.35,
    room: 0.1,
    ducks: true,
    ..PLAIN
};
static PAD: Patch = Patch {
    wave: Wave::Saw,
    copies: 3,
    spread: 0.14,
    attack: 0.25,
    decay: 1.0,
    sustain: 0.8,
    release: 0.35,
    cut: 1_600.0,
    gain: 0.10,
    room: 0.3,
    ducks: true,
    ..PLAIN
};
static LEAD: Patch = Patch {
    wave: Wave::Saw,
    copies: 3,
    spread: 0.16,
    attack: 0.008,
    decay: 0.5,
    sustain: 0.55,
    release: 0.12,
    cut: 3_200.0,
    opens: 1.2,
    closes: 0.2,
    vibrato: 0.10,
    gain: 0.23,
    echo: 0.32,
    room: 0.16,
    ..PLAIN
};
static BELL: Patch = Patch {
    bend: (3.0, 0.22, 0.25),
    decay: 0.7,
    release: 0.5,
    gain: 0.14,
    echo: 0.4,
    room: 0.35,
    ..PLAIN
};
/// A short bell, for many notes in a row.
static GLINT: Patch = Patch {
    decay: 0.22,
    release: 0.10,
    gain: 0.15,
    ..BELL
};
static KEYS: Patch = Patch {
    bend: (1.0, 0.16, 0.35),
    copies: 2,
    spread: 0.05,
    decay: 1.1,
    release: 0.18,
    cut: 3_800.0,
    gain: 0.20,
    room: 0.15,
    echo: 0.06,
    ..PLAIN
};
/// A string that is plucked with a feather, as on an oud.
static OUD: Patch = Patch {
    wave: Wave::Saw,
    copies: 2,
    spread: 0.05,
    breath: (0.5, 0.006),
    attack: 0.001,
    decay: 0.34,
    release: 0.12,
    cut: 850.0,
    opens: 2.7,
    closes: 0.08,
    rings: 0.2,
    gain: 0.42,
    echo: 0.14,
    room: 0.16,
    ..PLAIN
};
static NEY: Patch = Patch {
    wave: Wave::Triangle,
    breath: (0.16, 4.0),
    attack: 0.06,
    decay: 1.0,
    sustain: 0.85,
    release: 0.14,
    cut: 3_000.0,
    vibrato: 0.16,
    gain: 0.25,
    echo: 0.25,
    room: 0.35,
    ..PLAIN
};
static DUM: Patch = Patch {
    falls: (9.0, 0.022),
    decay: 0.20,
    breath: (0.2, 0.006),
    gain: 0.7,
    room: 0.08,
    ..PLAIN
};
static TEK: Patch = Patch {
    wave: Wave::Noise,
    attack: 0.001,
    decay: 0.05,
    pass: Pass::Band,
    cut: 2_900.0,
    rings: 0.5,
    gain: 0.9,
    room: 0.14,
    ..PLAIN
};
static CHIP: Patch = Patch {
    wave: Wave::Pulse(0.25),
    attack: 0.002,
    decay: 0.22,
    sustain: 0.25,
    release: 0.03,
    cut: 7_000.0,
    vibrato: 0.05,
    gain: 0.17,
    echo: 0.22,
    ..PLAIN
};
static CHIP_BASS: Patch = Patch {
    wave: Wave::Triangle,
    decay: 0.3,
    sustain: 0.5,
    gain: 0.38,
    ..PLAIN
};
static REESE: Patch = Patch {
    wave: Wave::Saw,
    copies: 3,
    spread: 0.22,
    sub: 0.6,
    attack: 0.01,
    decay: 1.0,
    sustain: 0.9,
    release: 0.06,
    cut: 520.0,
    rings: 0.25,
    gain: 0.32,
    ducks: true,
    ..PLAIN
};
static BRASS: Patch = Patch {
    wave: Wave::Saw,
    copies: 3,
    spread: 0.10,
    attack: 0.035,
    decay: 0.5,
    sustain: 0.7,
    release: 0.12,
    cut: 2_200.0,
    opens: 1.0,
    closes: 0.3,
    vibrato: 0.05,
    gain: 0.20,
    room: 0.4,
    ..PLAIN
};
static TIMPANI: Patch = Patch {
    falls: (4.0, 0.03),
    decay: 0.45,
    breath: (0.3, 0.008),
    gain: 0.7,
    room: 0.35,
    ..PLAIN
};
static SOFT_BASS: Patch = Patch {
    bend: (1.0, 0.10, 0.2),
    decay: 0.6,
    sustain: 0.3,
    cut: 900.0,
    gain: 0.40,
    ..PLAIN
};
static WARM: Patch = Patch {
    attack: 1.2,
    release: 1.6,
    cut: 700.0,
    gain: 0.13,
    room: 0.5,
    ducks: false,
    ..PAD
};

/// The notes of a bar that is being written.
struct Bar<'a> {
    notes: &'a mut Vec<Note>,
}

impl Bar<'_> {
    fn play(&mut self, patch: &'static Patch, at: f32, length: f32, pitch: f32, loud: f32) {
        self.place(patch, at, length, pitch, loud, 0.0);
    }

    fn place(
        &mut self,
        patch: &'static Patch,
        at: f32,
        length: f32,
        pitch: f32,
        loud: f32,
        side: f32,
    ) {
        self.notes.push(Note {
            patch,
            at,
            length,
            pitch,
            loud,
            side,
            pushes: false,
        });
    }

    /// Strikes a drum wherever the pattern has a letter: `x` is loud, `o` soft.
    fn drum(&mut self, patch: &'static Patch, pitch: f32, side: f32, pattern: &str) {
        for (at, letter) in pattern.bytes().enumerate() {
            let loud = match letter {
                b'x' => 1.0,
                b'o' => 0.45,
                _ => continue,
            };
            self.place(patch, at as f32, 1.0, pitch, loud, side);
        }
    }

    /// The big drum, which the others make way for.
    fn kick(&mut self, pattern: &str) {
        let first = self.notes.len();
        self.drum(&KICK, 32.0, 0.0, pattern);
        for note in &mut self.notes[first..] {
            note.pushes = true;
        }
    }

    fn chord(&mut self, patch: &'static Patch, at: f32, length: f32, chord: &[f32], loud: f32) {
        for pitch in chord {
            self.play(patch, at, length, *pitch, loud);
        }
    }

    /// Plays a tune such as `A4/3 C5/3 -/2`: names of notes and their lengths in sixteenths.
    fn tune(&mut self, patch: &'static Patch, higher: f32, loud: f32, tune: &str) {
        let mut at = 0.0;
        for word in tune.split_whitespace() {
            let (name, length) = word.split_once('/').unwrap_or((word, "1"));
            let length = length.parse().unwrap_or(1.0);
            if let Some(pitch) = pitch(name) {
                self.play(patch, at, length * 0.92, pitch + higher, loud);
            }
            at += length;
        }
    }
}

/// `C4` is 60. `b` lowers a note and `#` raises it.
fn pitch(name: &str) -> Option<f32> {
    let mut letters = name.chars();
    let step = match letters.next()? {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = letters.as_str();
    let (bent, octave) = match rest.as_bytes().first()? {
        b'#' => (1, &rest[1..]),
        b'b' => (-1, &rest[1..]),
        _ => (0, rest),
    };
    let octave: i32 = octave.parse().ok()?;
    Some((12 * (octave + 1) + step + bent) as f32)
}

/// The part of a piece that a bar is in, when each has eight bars, and the bar within it.
fn part(bar: u32, parts: u32) -> (u32, usize) {
    (bar / 8 % parts, (bar % 8) as usize)
}

/// Night drive: a straight beat, a rolling bass and a tune to hum.
pub struct Drive;

impl Drive {
    const CHORDS: [[f32; 4]; 4] = [
        [57.0, 60.0, 64.0, 67.0],
        [53.0, 57.0, 60.0, 64.0],
        [55.0, 60.0, 64.0, 67.0],
        [55.0, 59.0, 62.0, 67.0],
    ];
    const ROOTS: [f32; 4] = [33.0, 29.0, 36.0, 31.0];
    const VERSE: [&str; 8] = [
        "A4/3 C5/3 E5/4 D5/2 C5/4",
        "A4/3 C5/3 F5/4 E5/2 C5/4",
        "G4/3 C5/3 E5/4 G5/2 E5/4",
        "D5/6 B4/4 G4/2 B4/4",
        "A4/3 C5/3 E5/4 D5/2 C5/4",
        "A4/3 C5/3 F5/4 G5/2 A5/4",
        "G5/3 E5/3 C5/4 D5/2 E5/4",
        "D5/3 E5/3 D5/4 B4/6",
    ];
    const CHORUS: [&str; 8] = [
        "E5/6 A5/6 G5/4",
        "F5/6 C5/4 F5/2 E5/4",
        "E5/6 G5/6 E5/4",
        "D5/6 B4/4 D5/6",
        "E5/6 A5/6 B5/4",
        "C6/6 A5/4 F5/2 A5/4",
        "G5/6 E5/4 C5/2 E5/4",
        "D5/8 E5/4 B4/4",
    ];
}

impl Piece for Drive {
    const TEMPO: f32 = 122.0;
    const GAIN: f32 = 0.9;

    fn bar(bar: u32, _: &mut Dice, notes: &mut Vec<Note>) {
        let (part, at) = part(bar, 8);
        let mut now = Bar { notes };
        let chord = Self::CHORDS[at % 4];
        let root = Self::ROOTS[at % 4];
        let quiet = part == 4;
        now.chord(&PAD, 0.0, 15.5, &chord, if quiet { 1.0 } else { 0.8 });
        let turn = [0, 1, 2, 3, 2, 1, 2, 3, 0, 2, 1, 3, 2, 3, 1, 2];
        for (sixteenth, step) in turn.into_iter().enumerate() {
            let loud = if sixteenth % 4 == 0 { 1.0 } else { 0.7 };
            let side = if sixteenth % 2 == 0 { -0.5 } else { 0.5 };
            let pitch = chord[step] + 12.0;
            now.place(&ARP, sixteenth as f32, 0.8, pitch, loud, side);
        }
        if !quiet || at >= 4 {
            now.drum(&HAT, 60.0, 0.2, "oxoxoxoxoxoxoxox");
        }
        if !quiet {
            now.kick("x...x...x...x...");
            now.drum(&OPEN_HAT, 60.0, 0.2, "..x...x...x...x.");
            for eighth in 0..8 {
                let pitch = root + if eighth % 4 == 3 { 12.0 } else { 0.0 };
                now.play(&BASS, eighth as f32 * 2.0, 1.6, pitch, 1.0);
            }
        }
        if !quiet && (part > 0 || at >= 4) {
            now.drum(&CLAP, 60.0, 0.0, "....x.......x...");
        }
        if at == 0 && !quiet {
            now.play(&CRASH, 0.0, 16.0, 60.0, 1.0);
        }
        if quiet && at == 6 {
            now.play(&RISE, 0.0, 32.0, 60.0, 1.0);
        }
        if at == 7 && !quiet {
            now.drum(&SNARE, 52.0, 0.0, "............oxxx");
        }
        match part {
            2 | 5 => now.tune(&LEAD, 0.0, 0.9, Self::VERSE[at]),
            3 | 6 => now.tune(&LEAD, 0.0, 1.0, Self::CHORUS[at]),
            4 => now.tune(&BELL, 12.0, 0.8, Self::VERSE[at]),
            7 => {
                now.tune(&LEAD, 0.0, 0.9, Self::CHORUS[at]);
                now.tune(&BELL, 12.0, 0.5, Self::VERSE[at]);
            }
            _ => {}
        }
    }
}

/// A caravan in a hurry: hijaz over the rhythm maqsum.
pub struct Caravan;

impl Caravan {
    const FIRST: [&str; 4] = [
        "D4/2 Eb4/2 F#4/4 G4/2 F#4/2 Eb4/4",
        "D4/2 Eb4/2 F#4/2 G4/2 A4/4 G4/2 F#4/2",
        "Bb4/3 A4/3 G4/2 F#4/2 G4/2 A4/4",
        "G4/2 F#4/2 Eb4/4 D4/8",
    ];
    const SECOND: [&str; 4] = [
        "A4/4 Bb4/2 A4/2 G4/2 A4/2 G4/2 F#4/2",
        "G4/4 A4/2 G4/2 F#4/2 G4/2 F#4/2 Eb4/2",
        "F#4/3 G4/3 F#4/2 Eb4/2 F#4/2 Eb4/2 D4/2",
        "C4/2 D4/2 Eb4/2 F#4/2 D4/8",
    ];
    const FLUTE: [&str; 8] = [
        "D5/12 Eb5/4",
        "F#5/8 G5/4 F#5/4",
        "A5/10 Bb5/2 A5/4",
        "G5/6 F#5/2 Eb5/8",
        "F#5/8 Eb5/4 F#5/4",
        "G5/10 A5/2 G5/4",
        "F#5/6 Eb5/2 C5/4 Eb5/4",
        "D5/16",
    ];
    const ROOTS: [f32; 4] = [38.0, 38.0, 43.0, 38.0];
}

impl Piece for Caravan {
    const TEMPO: f32 = 116.0;
    const GAIN: f32 = 0.95;

    fn bar(bar: u32, dice: &mut Dice, notes: &mut Vec<Note>) {
        let (part, at) = part(bar, 7);
        let mut now = Bar { notes };
        let root = Self::ROOTS[at % 4];
        now.drum(&DUM, 38.0, 0.0, "x.......x.......");
        now.drum(&TEK, 60.0, 0.3, "..x...x.....x...");
        now.drum(&TEK, 60.0, -0.4, ".o.oo..o.oo..ooo");
        if dice.chance(0.3) {
            now.drum(&TEK, 60.0, 0.5, ".............oo.");
        }
        if part > 0 {
            now.kick("x.......x.......");
            now.drum(&HAT, 60.0, 0.2, "x.o.x.o.x.o.x.o.");
            for (when, higher) in [(0.0, 0.0), (3.0, 0.0), (6.0, 12.0), (8.0, 0.0), (11.0, 7.0)] {
                now.play(&BASS, when, 2.0, root + higher, 0.9);
            }
        }
        if part > 1 {
            now.drum(&CLAP, 60.0, 0.0, "....o.......x...");
        }
        now.chord(&PAD, 0.0, 15.5, &[50.0, 57.0], 0.8);
        match part {
            1 | 4 => now.tune(&OUD, 0.0, 1.0, Self::FIRST[at % 4]),
            2 | 5 => {
                let tune = if at < 4 { Self::SECOND } else { Self::FIRST };
                now.tune(&OUD, 0.0, 1.0, tune[at % 4]);
                now.tune(&OUD, 12.0, 0.45, tune[at % 4]);
            }
            3 | 6 => {
                now.tune(&NEY, 0.0, 1.0, Self::FLUTE[at]);
                now.tune(&OUD, 0.0, 0.6, Self::FIRST[at % 4]);
            }
            _ => {
                for (when, pitch) in [(0.0, 50.0), (6.0, 57.0), (8.0, 62.0), (12.0, 57.0)] {
                    now.play(&OUD, when, 3.0, pitch, 0.8);
                }
            }
        }
    }
}

/// The hall with the machines that take coins.
pub struct Arcade;

impl Arcade {
    const CHORDS: [[f32; 3]; 4] = [
        [60.0, 64.0, 67.0],
        [59.0, 62.0, 67.0],
        [57.0, 60.0, 64.0],
        [57.0, 60.0, 65.0],
    ];
    const ROOTS: [f32; 4] = [36.0, 43.0, 45.0, 41.0];
    const FIRST: [&str; 4] = [
        "E5/2 G5/2 C6/4 B5/2 G5/2 E5/4",
        "D5/2 G5/2 B5/4 A5/2 G5/2 D5/4",
        "C5/2 E5/2 A5/4 G5/2 E5/2 C5/4",
        "F5/2 A5/2 C6/2 A5/2 G5/2 A5/2 B5/4",
    ];
    const SECOND: [&str; 4] = [
        "C6/3 B5/3 G5/2 E5/2 G5/2 C6/4",
        "D6/3 B5/3 G5/2 B5/2 D6/2 B5/4",
        "C6/3 A5/3 E5/2 A5/2 C6/2 E6/4",
        "D6/2 C6/2 A5/2 F5/2 G5/4 B5/4",
    ];
}

impl Piece for Arcade {
    const TEMPO: f32 = 138.0;
    const GAIN: f32 = 0.95;

    fn bar(bar: u32, _: &mut Dice, notes: &mut Vec<Note>) {
        let (part, at) = part(bar, 6);
        let mut now = Bar { notes };
        let chord = Self::CHORDS[at % 4];
        let root = Self::ROOTS[at % 4];
        for eighth in 0..8 {
            let higher = if eighth % 2 == 1 { 12.0 } else { 0.0 };
            now.play(&CHIP_BASS, eighth as f32 * 2.0, 1.5, root + higher, 0.9);
        }
        for sixteenth in 0..16 {
            let side = if sixteenth % 2 == 0 { -0.6 } else { 0.6 };
            let pitch = chord[sixteenth % 3] + 12.0;
            now.place(&CHIP, sixteenth as f32, 0.6, pitch, 0.35, side);
        }
        now.drum(&HAT, 60.0, 0.2, "x.o.x.o.x.o.x.oo");
        if part != 3 {
            now.kick("x.....x.x.......");
            now.drum(&SNARE, 55.0, 0.0, "....x.......x...");
        } else if at == 7 {
            now.drum(&SNARE, 55.0, 0.0, "o.o.o.o.oooooxxx");
        }
        match part {
            1 | 4 => now.tune(&CHIP, 0.0, 1.0, Self::FIRST[at % 4]),
            2 | 5 => now.tune(&CHIP, 0.0, 1.0, Self::SECOND[at % 4]),
            3 => now.tune(&BELL, 0.0, 1.0, Self::FIRST[at % 4]),
            _ => {}
        }
    }
}

/// Fast drums for short clocks.
pub struct Blitz;

impl Blitz {
    const CHORDS: [[f32; 4]; 4] = [
        [64.0, 67.0, 71.0, 74.0],
        [60.0, 64.0, 67.0, 71.0],
        [62.0, 67.0, 71.0, 74.0],
        [62.0, 66.0, 69.0, 74.0],
    ];
    const ROOTS: [f32; 4] = [40.0, 36.0, 43.0, 38.0];
    const TUNE: [&str; 8] = [
        "B5/6 G5/4 E5/6",
        "D5/4 E5/4 G5/8",
        "G5/6 E5/4 C5/6",
        "B4/4 C5/4 E5/8",
        "D5/6 G5/4 B5/6",
        "A5/4 G5/4 D5/8",
        "F#5/6 A5/4 D6/6",
        "C6/4 A5/4 F#5/8",
    ];
}

impl Piece for Blitz {
    const TEMPO: f32 = 172.0;
    const GAIN: f32 = 0.9;

    fn bar(bar: u32, dice: &mut Dice, notes: &mut Vec<Note>) {
        // A chord lasts two bars here.
        let (part, at) = part(bar, 7);
        let mut now = Bar { notes };
        let chord = Self::CHORDS[at / 2];
        let root = Self::ROOTS[at / 2];
        now.chord(&PAD, 0.0, 15.8, &chord, 0.9);
        if part > 0 && part != 4 {
            now.kick(if at % 2 == 0 {
                "x.........x....."
            } else {
                "x.x.......x....."
            });
            now.drum(&SNARE, 54.0, 0.0, "....x.......x...");
            now.drum(&SNARE, 54.0, 0.2, ".......o.o....o.");
            now.drum(&HAT, 60.0, 0.3, "x.x.x.x.x.x.x.x.");
            if dice.chance(0.4) {
                now.drum(&HAT, 60.0, -0.4, "...o...o.o...o.o");
            }
            now.play(&REESE, 0.0, 9.5, root, 0.9);
            now.play(&REESE, 10.0, 2.5, root + 12.0, 0.7);
            now.play(&REESE, 13.0, 2.8, root + 7.0, 0.8);
        } else {
            now.drum(&HAT, 60.0, 0.3, "o...o...o...o.o.");
            now.play(&REESE, 0.0, 15.5, root, 0.5);
        }
        if at == 0 && part > 0 {
            now.play(&CRASH, 0.0, 16.0, 60.0, 1.0);
        }
        for eighth in 0..8 {
            let pitch = chord[[0, 2, 1, 3, 2, 3, 1, 2][eighth]] + 12.0;
            let side = if eighth % 2 == 0 { -0.5 } else { 0.5 };
            now.place(&GLINT, eighth as f32 * 2.0, 1.5, pitch, 0.8, side);
        }
        if matches!(part, 2 | 3 | 5 | 6) {
            now.tune(&LEAD, 0.0, 0.85, Self::TUNE[at]);
        }
    }
}

/// An army sets out.
pub struct March;

impl March {
    const TUNE: [&str; 8] = [
        "D4/6 D4/2 A4/6 A4/2",
        "G4/4 F4/4 E4/6 D4/2",
        "F4/6 G4/2 A4/6 C5/2",
        "Bb4/4 A4/4 A4/8",
        "D5/6 C5/2 Bb4/6 A4/2",
        "Bb4/4 A4/4 G4/6 F4/2",
        "E4/6 F4/2 G4/4 E4/4",
        "D4/12 -/4",
    ];
    const CHORDS: [[f32; 3]; 8] = [
        [50.0, 53.0, 57.0],
        [48.0, 52.0, 55.0],
        [53.0, 57.0, 60.0],
        [50.0, 53.0, 57.0],
        [46.0, 50.0, 53.0],
        [43.0, 46.0, 50.0],
        [45.0, 49.0, 52.0],
        [50.0, 53.0, 57.0],
    ];
}

impl Piece for March {
    const TEMPO: f32 = 104.0;
    const GAIN: f32 = 0.95;

    fn bar(bar: u32, _: &mut Dice, notes: &mut Vec<Note>) {
        let (part, at) = part(bar, 4);
        let mut now = Bar { notes };
        let chord = Self::CHORDS[at];
        now.drum(&TIMPANI, chord[0] - 12.0, 0.0, "x.......x.....o.");
        now.drum(&SNARE, 57.0, 0.25, "x..ox.o.x..ox.oo");
        if at == 7 {
            now.drum(&SNARE, 57.0, 0.25, "........oooooooo");
        }
        if at == 0 && part > 0 {
            now.play(&CRASH, 0.0, 16.0, 60.0, 1.0);
        }
        for quarter in 0..4 {
            now.chord(&BRASS, quarter as f32 * 4.0, 2.4, &chord, 0.42);
            let root = chord[0] - if quarter % 2 == 0 { 12.0 } else { 5.0 };
            now.play(&BASS, quarter as f32 * 4.0, 3.0, root, 0.9);
        }
        if part > 0 {
            now.tune(&BRASS, 0.0, 1.0, Self::TUNE[at]);
        }
        if part > 1 {
            now.tune(&BRASS, 12.0, 0.55, Self::TUNE[at]);
        }
        if part == 3 {
            now.chord(&PAD, 0.0, 15.8, &chord.map(|pitch| pitch + 12.0), 0.9);
        }
    }
}

/// A slow beat and an electric piano, late in a café.
pub struct Cafe;

impl Cafe {
    const CHORDS: [[f32; 4]; 4] = [
        [53.0, 57.0, 60.0, 64.0],
        [53.0, 55.0, 59.0, 64.0],
        [52.0, 55.0, 59.0, 62.0],
        [49.0, 55.0, 58.0, 64.0],
    ];
    const ROOTS: [f32; 4] = [38.0, 43.0, 36.0, 45.0];
    /// What fits all four chords.
    const SCALE: [f32; 7] = [69.0, 71.0, 72.0, 74.0, 76.0, 79.0, 81.0];
}

impl Piece for Cafe {
    const TEMPO: f32 = 84.0;
    const SWING: f32 = 0.3;
    const GAIN: f32 = 1.15;

    fn bar(bar: u32, dice: &mut Dice, notes: &mut Vec<Note>) {
        let (part, at) = part(bar, 4);
        let mut now = Bar { notes };
        let chord = Self::CHORDS[at % 4];
        let root = Self::ROOTS[at % 4];
        now.chord(&KEYS, 0.0, 5.5, &chord, 1.0);
        now.chord(&KEYS, 7.0, 2.0, &chord, 0.6);
        if dice.chance(0.5) {
            now.chord(&KEYS, 12.0, 3.0, &chord, 0.5);
        }
        now.play(&SOFT_BASS, 0.0, 5.0, root, 1.0);
        now.play(&SOFT_BASS, 7.0, 2.0, root, 0.7);
        now.play(&SOFT_BASS, 10.0, 4.0, root + 7.0, 0.8);
        if part > 0 || at >= 4 {
            now.kick(if at % 2 == 0 {
                "x......o..x....."
            } else {
                "x......x..o....."
            });
            now.drum(&SNARE, 52.0, 0.0, "....x.......x...");
            now.drum(&HAT, 60.0, 0.25, "x.o.x.oox.o.x.o.");
        }
        if part % 2 == 1 {
            // Steps to a neighbour most of the time, so that it sings.
            let mut place = dice.below(Self::SCALE.len());
            let mut when = [0.0, 2.0, 4.0][dice.below(3)];
            while when < 15.0 {
                now.play(&BELL, when, 3.0, Self::SCALE[place], 0.75);
                when += [2.0, 3.0, 4.0, 6.0][dice.below(4)];
                let up = dice.chance(0.5);
                place = if up {
                    place + 1
                } else {
                    place.saturating_sub(1)
                };
                place = place.min(Self::SCALE.len() - 1);
            }
        }
    }
}

/// Long chords and a few bells, for thinking.
pub struct Night;

impl Night {
    const CHORDS: [[f32; 4]; 4] = [
        [45.0, 52.0, 59.0, 60.0],
        [41.0, 52.0, 57.0, 60.0],
        [43.0, 50.0, 59.0, 62.0],
        [40.0, 52.0, 55.0, 59.0],
    ];
    const SCALE: [f32; 7] = [69.0, 71.0, 72.0, 76.0, 79.0, 81.0, 84.0];
}

impl Piece for Night {
    const TEMPO: f32 = 66.0;
    const GAIN: f32 = 1.5;

    fn bar(bar: u32, dice: &mut Dice, notes: &mut Vec<Note>) {
        let mut now = Bar { notes };
        if bar.is_multiple_of(2) {
            let chord = Self::CHORDS[(bar / 2 % 4) as usize];
            now.chord(&WARM, 0.0, 30.0, &chord, 1.0);
            now.play(&SOFT_BASS, 0.0, 12.0, chord[0] - 12.0, 0.5);
        }
        for when in [0.0, 6.0, 10.0] {
            if dice.chance(0.55) {
                let pitch = Self::SCALE[dice.below(Self::SCALE.len())];
                let side = dice.noise() * 0.8;
                now.place(&BELL, when, 4.0, pitch, 0.7, side);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_notes_are_read() {
        assert_eq!(pitch("A4"), Some(69.0));
        assert_eq!(pitch("C4"), Some(60.0));
        assert_eq!(pitch("Bb4"), Some(70.0));
        assert_eq!(pitch("F#5"), Some(78.0));
        assert_eq!(pitch("-"), None);
        assert_eq!(pitch("H2"), None);
    }

    #[test]
    fn every_line_of_a_tune_fills_its_bar() {
        let lines = [
            &Drive::VERSE[..],
            &Drive::CHORUS,
            &Caravan::FIRST,
            &Caravan::SECOND,
            &Caravan::FLUTE,
            &Arcade::FIRST,
            &Arcade::SECOND,
            &Blitz::TUNE,
            &March::TUNE,
        ];
        for line in lines.into_iter().flatten() {
            let length: f32 = line
                .split_whitespace()
                .map(|word| {
                    let (name, length) = word.split_once('/').expect("a length");
                    assert!(name == "-" || pitch(name).is_some(), "{line}");
                    length.parse::<f32>().expect("a number")
                })
                .sum();
            assert_eq!(length, 16.0, "{line}");
        }
    }
}
