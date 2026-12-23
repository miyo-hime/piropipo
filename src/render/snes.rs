// the snes card's driver: it turns a pattern's lanes into the key-ons, key-offs, and pitch and volume writes a song engine makes,
// and runs them through our s-dsp at the chip's own 32 khz. arps and slides keep the nes card's step schedule, so check's pacing
// rules and reports mean the same thing on both

use super::{RenderError, Silence, Staff, Tail, charged, clock_at, lattice, staff, steps, timing};
use crate::bank::{self, Instrument, Kind};
use crate::dsp::{Adsr, Chip, FULL_PITCH, Key, RATE, RELEASE, Source, VOICES};
use crate::profile::{self, Flaw, SNES, Seat};
use crate::score::{Bend, Lane, Note, Pattern, Position, Song, Vibrato};
use std::f64::consts::TAU;

// the driver rewrites pitch and volume every 16 samples, half a millisecond
const TICK: u64 = 16;

enum Contour { Still(f64), Shake { pitch: f64, cents: f64, hz: f64, from: u64 }, Steps(Vec<(u64, f64)>), Glide { from: f64, to: f64, start: u64, land: u64 } }

impl Contour {
    fn at(&self, t: u64) -> f64 {
        match self {
            Contour::Still(pitch) => *pitch,
            Contour::Shake { pitch, cents, hz, from } if t >= *from => pitch + cents / 100.0 * (TAU * hz * (t - from) as f64 / f64::from(RATE)).sin(),
            Contour::Shake { pitch, .. } => *pitch,
            // the steps are in time order: the last one at or before t, or the first before any has come
            Contour::Steps(steps) => steps[steps.partition_point(|(at, _)| *at <= t).saturating_sub(1)].1,
            Contour::Glide { to, land, .. } if t >= *land => *to,
            Contour::Glide { from, to, start, land } => from + (to - from) * t.saturating_sub(*start) as f64 / (land - start).max(1) as f64,
        }
    }

    // the samples where the pitch has to be written exactly, not on the next tick: each arp step, and where a glide lands
    fn turns(&self, t: u64) -> bool {
        match self { Contour::Steps(steps) => steps.binary_search_by_key(&t, |(at, _)| *at).is_ok(), Contour::Glide { land, .. } => *land == t, _ => false }
    }
}

// a pitched note on the chip's clock. `off` is None when a legato lane ties the note into the next one; `tied` when this note continues the last without a key-on
struct Span<'n> { note: &'n Note, start: u64, end: u64, off: Option<u64>, tied: bool }

struct Strike { voice: usize, at: Position, line: usize, start: u64, end: u64, off: Option<u64>, tied: bool, source: Source, adsr: Adsr, echo: bool, level: [i32; 2], fade: bool, contour: Contour, tone: Option<&'static Instrument>, fixed: u16, clock: Option<u8> }

#[derive(Debug, Clone, Copy)]
struct Held { inst: &'static Instrument, rung: u64 }

// the chip, which voices the last play left held into this one, what each voice was last keyed on with, which voices the last
// play's own notes were heard on, and the tied notes the chip heard go silent
#[derive(Debug, Clone)]
pub struct Stage { chip: Chip, held: [Option<Held>; VOICES], voices: [Hold; VOICES], sounded: [bool; VOICES], silences: Vec<Silence> }

// per voice: the noise clock it was keyed on with and where, whether its envelope has risen since, whether a tie has carried
// it on, whether its chain has keyed off, and whether its chain's silence is already told
#[derive(Debug, Clone, Copy, Default)]
struct Hold { noise: Option<(u8, Position)>, risen: bool, tied: bool, released: bool, told: bool }

impl Stage {
    pub fn silences(&mut self) -> Vec<Silence> {
        for hold in &mut self.voices { hold.told = false; }
        std::mem::take(&mut self.silences)
    }

    pub fn sounded(&self, lane: &str) -> bool { SNES.parts.iter().zip(self.sounded).any(|(part, sounded)| sounded && part.name == lane) }
}

struct Plan { strikes: Vec<Strike>, holds: [Option<Held>; VOICES], len: u64 }

impl Strike {
    fn pitch(&self, t: u64) -> u16 { self.tone.map_or(self.fixed, |inst| inst.register(self.contour.at(t)).unwrap_or(FULL_PITCH)) }

    // a fade runs the volume down to nothing by the key-off, so the release that follows is silent
    fn volume(&self, t: u64) -> [i32; 2] {
        if !self.fade { return self.level; }
        let stop = self.off.unwrap_or(self.end);
        let left = stop.saturating_sub(t) as f64 / (stop - self.start).max(1) as f64;
        self.level.map(|v| (f64::from(v) * left).round() as i32)
    }
}

// the key-off lands one release before the written end, so the release is over when the next note or the rest begins;
// a note too short for that keys off halfway and lets its release spill. a legato chain is one note here, and one carried in from the
// last play can be due before this play starts: sample 0 belongs to the tie, so sample 1 is the soonest it can go
fn gate(end: u64, rung: u64) -> u64 { end.saturating_sub(if rung > 2 * RELEASE { RELEASE } else { rung.div_ceil(2) }).max(1) }

fn sample(tempo: u32, staff: Staff, units: u64) -> u64 { u64::try_from(clock_at(RATE, tempo, staff.grid, units)).unwrap_or(u64::MAX) }

fn wakes(vib: &Vibrato, start: u64) -> u64 { start + (u64::from(vib.delay) * u64::from(RATE)).div_ceil(60) }

impl Span<'_> {
    fn late(&self) -> Option<Flaw> {
        let (Some(Bend::Vibrato(vib)), Some(off)) = (&self.note.ornaments.bend, self.off) else { return None };
        (wakes(vib, self.start) >= off).then(|| Flaw::Released { frames: vib.delay, held_ms: (off - self.start) as f64 * 1000.0 / f64::from(RATE) })
    }
}

fn phrase<'n>(tempo: u32, staff: Staff, pattern: &Pattern, lane: &'n Lane, legato: bool, carried: Option<u64>) -> (Vec<Span<'n>>, Option<u64>) {
    let len = sample(tempo, staff, u64::from(pattern.bars) * u64::from(pattern.grid) * staff.unit);
    let mut spans: Vec<Span> = lane.notes.iter().filter(|n| n.pitch.is_some()).map(|note| {
        let first = note.at.tick(pattern.grid) * staff.unit;
        Span { note, start: sample(tempo, staff, first), end: sample(tempo, staff, first + staff.span(note.len)), off: None, tied: false }
    }).collect();
    spans.sort_by_key(|s| s.start);
    let mut before = carried.map(|_| 0);
    for span in &mut spans { span.tied = legato && before.replace(span.end) == Some(span.start); }
    let mut left = None;
    for chain in spans.chunk_by_mut(|_, next| next.tied) {
        let (Some(&Span { start, tied, .. }), Some(&Span { end, .. })) = (chain.first(), chain.last()) else { continue };
        let rung = end.saturating_sub(start) + carried.filter(|_| tied).unwrap_or(0);
        if legato && end == len { left = Some(rung); continue; }
        let off = gate(end, rung);
        // a tie that lands after the key-off only moves the pitch the release fades on
        for span in chain { span.off = (span.end >= off).then_some(if span.start < off { off } else { span.end }); }
    }
    (spans, left)
}

pub fn vet(tempo: u32, staff: Staff, pattern: &Pattern, lane: &Lane, seat: &Seat) -> Result<(), RenderError> {
    let (spans, _) = phrase(tempo, staff, pattern, lane, seat.setup.patch.is_some_and(|p| p.legato), None);
    spans.iter().find_map(|s| Some((s.note.at, s.late()?))).map_or(Ok(()), |(at, flaw)| Err(RenderError::Ornament { lane: lane.name.clone(), at, flaw, played: None }))
}

// every strike a pattern makes, where it keys on and off, checked note by note the way the renderer plays it
fn plan(song: &Song, pattern: &Pattern, held: [Option<Held>; VOICES]) -> Result<Plan, RenderError> {
    let card = &SNES;
    if !(1..=255).contains(&song.tempo) { return Err(RenderError::Tempo(song.tempo)); }
    let tempo = song.tempo;
    let staff = staff(pattern.beats, pattern.grid)?;
    if let Some(stray) = pattern.lanes.iter().find_map(|l| card.part(&l.name).err()) { return Err(charged("", stray)); }
    let whole = u64::from(pattern.bars) * u64::from(pattern.grid) * staff.unit;
    let len = sample(tempo, staff, whole);
    let mut strikes: Vec<Strike> = Vec::new();
    let mut holds = [None; VOICES];
    for (voice, part) in card.parts.iter().enumerate() {
        let Some(lane) = pattern.lanes.iter().find(|l| l.name == part.name) else { continue };
        let name = lane.name.as_str();
        let seat = part.seat(&lane.params).map_err(|breach| charged(name, breach))?;
        let Some(inst) = seat.inst else { continue };
        let (pan, echo, legato) = seat.setup.patch.map_or((0, false, false), |p| (i32::from(p.pan), p.echo, p.legato));
        let mut notes: Vec<_> = lane.notes.iter().collect();
        notes.sort_by_key(|n| n.at.tick(pattern.grid));
        let mut cursor = 0;
        for note in notes {
            let Position { bar, slot } = note.at;
            let first = note.at.tick(pattern.grid) * staff.unit;
            let last = first + staff.span(note.len);
            if bar == 0 || slot == 0 || slot > pattern.grid || note.len == 0 || first < cursor || last > whole { return Err(RenderError::Misfit { lane: name.into(), at: note.at }); }
            cursor = last;
        }
        let (spans, left) = phrase(tempo, staff, pattern, lane, legato, held[voice].filter(|h| h.inst == inst).map(|h| h.rung));
        holds[voice] = left.map(|rung| Held { inst, rung });
        for span in spans {
            let Span { note, start, end, off, tied } = span;
            let Some(pitch) = note.pitch else { continue };
            let (first, units) = (note.at.tick(pattern.grid) * staff.unit, staff.span(note.len));
            seat.plays(note).map_err(|breach| charged(name, breach))?;
            timing(tempo, staff, first, note, pitch).and(span.late().map_or(Ok(()), Err)).map_err(|flaw: Flaw| RenderError::Ornament { lane: name.into(), at: note.at, flaw, played: None })?;
            let reg = i32::from(note.ornaments.vol.unwrap_or(seat.setup.volume)) * 8;
            let level = [reg * (8 - pan).min(8) / 8, reg * (8 + pan).min(8) / 8];
            let written = f64::from(pitch);
            let (source, adsr, tone, fixed, clock) = match inst.kind {
                Kind::Tone(sample) => (sample.source(), seat.adsr().unwrap_or(inst.adsr), Some(inst), 0, None),
                Kind::Kit(_) => {
                    let drum = inst.drum(pitch).ok_or_else(|| charged(name, profile::Breach::Drumless { at: note.at, pitch }))?;
                    (drum.sample.source(), seat.setup.patch.and_then(|p| p.adsr).unwrap_or(drum.adsr), None, bank::stored_register(drum.sample), None)
                }
                Kind::Noise => {
                    let adsr = seat.adsr().unwrap_or(inst.adsr);
                    let audible = level != [0, 0] && off.is_none_or(|off| adsr.rises_within(off - start));
                    (Source::Noise, adsr, None, 0, audible.then(|| profile::clock(pitch)))
                }
            };
            let walk = |count: usize| {
                let grain = u64::from(lattice(staff.grid) / staff.grid);
                let origin = first * grain;
                steps(tempo, staff.grid, units).into_iter().scan(origin, |cum, len| { let from = *cum; *cum += len; Some(from) }).take(count).map(|u| u64::try_from(clock_at(RATE, tempo, lattice(staff.grid), u)).unwrap_or(u64::MAX)).collect::<Vec<_>>()
            };
            let contour = match &note.ornaments.bend {
                _ if tone.is_none() => Contour::Still(written),
                None => Contour::Still(written),
                Some(Bend::Vibrato(vib)) => Contour::Shake { pitch: written, cents: vib.cents, hz: vib.hertz(), from: wakes(vib, start) },
                Some(Bend::Arpeggio(offsets)) => Contour::Steps(walk(usize::MAX).into_iter().zip(offsets.iter().cycle()).map(|(t, o)| (t, written + f64::from(*o))).collect()),
                Some(Bend::Slide(from)) => {
                    let semitones = usize::from(pitch.abs_diff(*from));
                    let land = walk(semitones + 1).get(semitones).copied().unwrap_or(end);
                    Contour::Glide { from: f64::from(*from), to: written, start, land }
                }
            };
            strikes.push(Strike { voice, at: note.at, line: note.line, start, end, off, tied, source, adsr, echo, level, fade: note.ornaments.fade, contour, tone, fixed, clock });
        }
    }
    strikes.sort_by_key(|s| (s.start, s.voice));
    Ok(Plan { strikes, holds, len })
}

// the chip has one noise clock. at every noise key-on, any other voice the chip still has sounding (a release included, a held
// note drained to silence not) on a different clock is a clash; voices keyed on the same sample count in voice order, after any that the sample struck again
fn clash(chip: &Chip, voices: &[Hold; VOICES], fresh: &[bool; VOICES]) -> Result<(), RenderError> {
    for voice in (0..VOICES).filter(|&v| fresh[v]) {
        let Some((clock, at)) = voices[voice].noise else { continue };
        let holder = (0..VOICES).filter(|&o| o != voice && (!fresh[o] || o < voice) && chip.sounding(o)).find_map(|o| voices[o].noise.filter(|n| n.0 != clock).map(|n| (o, n)));
        if let Some((other, (holds, held))) = holder {
            return Err(RenderError::Card { lane: Some(SNES.parts[voice].name.to_owned()), breach: profile::Breach::Clock { at, clock, lane: SNES.parts[other].name.to_owned(), held, holds } });
        }
    }
    Ok(())
}

pub fn press(song: &Song, pattern: &Pattern, stage: &mut Option<Stage>) -> Result<Vec<[i16; 2]>, RenderError> { opening(song, pattern, stage, u64::MAX) }

pub fn opening(song: &Song, pattern: &Pattern, stage: &mut Option<Stage>, frames: u64) -> Result<Vec<[i16; 2]>, RenderError> {
    let room = SNES.room(song).map_err(|breach| charged("", breach))?;
    let Plan { strikes, holds, len } = plan(song, pattern, stage.as_ref().map_or([None; VOICES], |s| s.held))?;
    let stage = stage.get_or_insert_with(|| Stage { chip: room.map_or_else(|| Chip::new(0, 0, 0), |r| Chip::new(r.delay, r.feedback, r.wet)), held: [None; VOICES], voices: [Hold::default(); VOICES], sounded: [false; VOICES], silences: Vec::new() });
    // a voice held from the last play that nothing here takes up is let go on this play's first sample
    for (voice, held) in stage.held.iter().enumerate() {
        if held.is_some() && !strikes.iter().any(|s| s.voice == voice && s.tied && s.start == 0) { stage.chip.key_off(voice); }
    }
    stage.held = holds;
    stage.sounded = [false; VOICES];
    let Stage { chip, voices, sounded, silences, .. } = stage;
    let len = len.min(frames);
    let mut out = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    let mut struck = [false; VOICES];
    let mut live: [Option<usize>; VOICES] = [None; VOICES];
    let mut next = 0;
    for t in 0..len {
        for (voice, slot) in live.iter_mut().enumerate() {
            if let Some(strike) = slot.map(|i| &strikes[i]).filter(|s| s.off == Some(t)) {
                // a fade's last word is silence, written as the key-off lands so the release has nothing left to sound
                if strike.fade { chip.volume(voice, [0, 0]); }
                chip.key_off(voice);
                voices[voice].released = true;
                *slot = None;
            }
        }
        let mut fresh = [false; VOICES];
        while let Some(strike) = strikes.get(next).filter(|s| s.start == t) {
            if let Some(clock) = strike.clock { chip.noise_clock(clock); }
            if strike.tied && (chip.ringing(strike.voice) || voices[strike.voice].released) {
                // a tie keeps the envelope running, but the lane may have rerouted the echo or changed the envelope's rates
                chip.route(strike.voice, strike.echo, strike.adsr);
                chip.pitch(strike.voice, strike.pitch(t));
                chip.volume(strike.voice, strike.volume(t));
                voices[strike.voice].tied = true;
            } else {
                chip.key_on(strike.voice, Key { source: strike.source, adsr: strike.adsr, pitch: strike.pitch(t), volume: strike.volume(t), echo: strike.echo });
                voices[strike.voice] = Hold { noise: strike.clock.map(|c| (c, strike.at)), ..Hold::default() };
                fresh[strike.voice] = true;
            }
            live[strike.voice] = Some(next);
            struck[strike.voice] = true;
            next += 1;
        }
        clash(chip, voices, &fresh)?;
        for (voice, slot) in live.iter().enumerate() {
            let Some(strike) = slot.map(|i| &strikes[i]) else { continue };
            if t % TICK == 0 || strike.contour.turns(t) {
                chip.pitch(voice, strike.pitch(t));
                chip.volume(voice, strike.volume(t));
            }
            // a legato chain is one key-on: an instrument that fades while held can run out partway, and the chip hears the rest as silence
            let hold = &mut voices[voice];
            if hold.tied && hold.risen && !hold.released && !hold.told && chip.level(voice) == 0 {
                hold.told = true;
                silences.push(Silence { pattern: pattern.name.clone(), lane: SNES.parts[voice].name, at: strike.at, line: strike.line, inst: strike.tone.map_or("", |i| i.name) });
            }
        }
        out.push(chip.sample());
        for (voice, hold) in voices.iter_mut().enumerate() {
            hold.risen |= chip.level(voice) > 0;
            sounded[voice] |= struck[voice] && chip.spoke(voice);
        }
    }
    // a fade held into the next play has run its course by the end of this one: write its silence before anything lets it go
    for (voice, slot) in live.iter().enumerate() {
        if slot.is_some_and(|i| strikes[i].fade) { chip.volume(voice, [0, 0]); }
    }
    Ok(out)
}

// the song is over: let go of anything still held, let the chip run on, and measure how long it keeps sounding above -60 dbfs
// (ten seconds at most)
pub fn tail(stage: &Stage) -> Tail {
    let mut chip = stage.chip.clone();
    for voice in 0..VOICES { chip.key_off(voice); }
    let (mut heard, mut peak, mut capped) = (0, 0i16, true);
    for i in 0..u64::from(RATE) * 10 {
        let loudest = chip.sample().iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        peak = peak.max(i16::try_from(loudest).unwrap_or(i16::MAX));
        if loudest > 33 { heard = i + 1; }
        if i > heard + u64::from(RATE) / 2 { capped = false; break; }
    }
    Tail { ms: heard as f64 * 1000.0 / f64::from(RATE), peak, capped }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bank::BANK;
    use crate::render::Stencils;

    fn song(text: &str) -> Song { Song::parse(text).unwrap_or_else(|errors| panic!("the test score doesn't parse: {errors:?}")) }

    fn heard(head: &str, lanes: &str) -> Vec<[i16; 2]> {
        let song = song(&format!("song \"s\" tempo 120 profile snes{head}\npattern p bars 1 grid 4\n{lanes}"));
        press(&song, &song.patterns[0], &mut None).unwrap_or_else(|e| panic!("{e}"))
    }

    fn rises(samples: &[[i16; 2]]) -> usize { samples.windows(2).filter(|w| w[0][0] < 0 && w[1][0] >= 0).count() }

    #[test]
    fn every_playable_pitch_lands_within_half_a_register_step_of_concert() {
        for inst in BANK {
            let Kind::Tone(sample) = inst.kind else { continue };
            let bank::Tune::Root(root) = sample.tune else { continue };
            for pitch in inst.low..=inst.high {
                let concert = 440.0 * 2f64.powf((f64::from(pitch) - 69.0) / 12.0);
                let reg = inst.register(f64::from(pitch)).unwrap_or_else(|| panic!("{} {} has no register", inst.name, profile::named(pitch)));
                let off = 1200.0 * (root * f64::from(reg) / 4096.0 / concert).log2();
                let step = 1200.0 * (1.0 + 0.5 / f64::from(reg)).log2();
                assert!(off.abs() <= step + 1e-9, "{} {} sounds {off:+.2} cents off, more than the register's half step of {step:.2}", inst.name, profile::named(pitch));
            }
        }
    }

    #[test]
    fn a_held_note_sounds_its_pitch_in_the_wav() {
        // two seconds of a4 on the ocarina, nearly a sine: 880 upward zero crossings, give or take the attack
        let out = heard("", "lane voice1 inst ocarina\n  1: A4 x4\n");
        assert_eq!(out.len(), 64_000);
        let crossings = rises(&out[2_000..62_000]);
        assert!((crossings as f64 - 60_000.0 / 32_000.0 * 440.0).abs() <= 2.0, "{crossings} crossings in 1.875 s");
    }

    #[test]
    fn a_rest_is_silent_to_the_sample_once_the_release_is_spent() {
        let out = heard("", "lane voice1 inst organ\n  1: C4 x1\n  2: - x1\n  3: E4 x1\n");
        let quarter = 16_000;
        assert!(out[..quarter].iter().any(|s| s[0] != 0));
        assert!(out[quarter..2 * quarter].iter().all(|s| *s == [0, 0]), "the key-off lands one release early, so the rest is clean from its first sample");
        assert!(out[2 * quarter..2 * quarter + 64].iter().any(|s| s[0] != 0), "the next note speaks at once");
        assert!(out[3 * quarter..].iter().all(|s| *s == [0, 0]));
    }

    #[test]
    fn pan_moves_the_voice_between_the_speakers() {
        let level = |pan: &str| { let out = heard("", &format!("lane voice1 inst organ{pan}\n  1: A4 x4\n")); [0, 1].map(|c| out.iter().map(|s| i64::from(s[c]).pow(2)).sum::<i64>()) };
        let [l, r] = level(" pan -8");
        assert!(l > 0 && r == 0, "hard left leaves the right speaker silent: {l} {r}");
        let [l, r] = level("");
        assert_eq!(l, r, "centre is the same on both sides");
        let [l, r] = level(" pan 4");
        assert!(r > l && l > 0);
    }

    #[test]
    fn the_echo_repeats_the_voices_that_send_to_it() {
        let wet = heard(" echo 64ms feedback 0 wet 100", "lane voice1 inst organ echo on\n  1: A4 x1\n");
        let dry = heard(" echo 64ms feedback 0 wet 100", "lane voice1 inst organ\n  1: A4 x1\n");
        let quarter = 16_000;
        assert!(dry[quarter..].iter().all(|s| *s == [0, 0]), "a voice that doesn't send is dry");
        let tail: Vec<usize> = wet[quarter..].iter().enumerate().filter(|(_, s)| **s != [0, 0]).map(|(i, _)| i).collect();
        let last = *tail.last().unwrap();
        assert!(!tail.is_empty() && last <= 4 * 512 + 16, "with no feedback the echo is one repeat, 64 ms behind: rings to {last}");
    }

    #[test]
    fn a_fade_lands_on_silence_by_the_key_off() {
        let out = heard("", "lane voice1 inst organ\n  1: A4 x4 fade\n");
        let loud = |range: std::ops::Range<usize>| out[range].iter().map(|s| s[0].unsigned_abs()).max().unwrap();
        assert!(loud(1_000..4_000) > 6 * loud(56_000..60_000));
        assert!(out[64_000 - RELEASE as usize..].iter().all(|s| *s == [0, 0]));
    }

    #[test]
    fn the_kit_hears_the_letter_and_not_the_octave() {
        let snare = |octave: u8| heard("", &format!("lane voice8 inst kit\n  1: D{octave} x1\n"));
        assert_eq!(snare(2), snare(6));
        assert_ne!(snare(2), heard("", "lane voice8 inst kit\n  1: C2 x1\n"));
    }

    #[test]
    fn the_chip_carries_from_play_to_play() {
        let song = song("song \"s\" tempo 120 profile snes echo 160ms\npattern p bars 1 grid 4\nlane voice1 inst organ echo on\n  1: A4 x1\n  2: - x3\npattern q bars 1 grid 4\nlane voice1 inst organ\n  1: - x4\n");
        let mut stencils = Stencils::default();
        crate::render::press(&song, &song.patterns[0], &mut stencils).unwrap();
        let after = crate::render::press(&song, &song.patterns[1], &mut stencils).unwrap().stereo.unwrap();
        let fresh = crate::render::press(&song, &song.patterns[1], &mut Stencils::default()).unwrap().stereo.unwrap();
        assert!(fresh.iter().all(|s| *s == [0, 0]));
        assert!(after[..8_000].iter().any(|s| *s != [0, 0]), "the echo from the first play rings on into the second");
    }

    fn quietest(out: &[[i16; 2]], around: usize) -> f64 {
        out[around - 600..around + 600].chunks(64).map(|w| (w.iter().map(|s| f64::from(s[0]).powi(2)).sum::<f64>() / 64.0).sqrt()).fold(f64::MAX, f64::min)
    }

    #[test]
    fn a_legato_lane_ties_back_to_back_notes_without_a_key_on() {
        let lanes = |legato: &str| format!("lane voice1 inst strings vol 12{legato}\n  1: A3 x2\n  3: C#4 x2\n");
        let tied = heard("", &lanes(" legato on"));
        let struck = heard("", &lanes(""));
        let steady = quietest(&tied, 8_000);
        assert!(quietest(&tied, 32_000) > steady / 2.0, "the tie keeps the voice sounding through the change");
        assert!(quietest(&struck, 32_000) < steady / 10.0, "without legato the voice releases and swells again");
        assert_eq!(tied[..31_000], struck[..31_000], "everything before the first note's gate is the same render");
        let rises = |from: usize| tied[from..from + 16_000].windows(2).filter(|w| w[0][0] < 0 && w[1][0] >= 0).count();
        assert!(rises(36_000) > rises(12_000), "the pitch moves up at the tie: {} then {}", rises(12_000), rises(36_000));
    }

    #[test]
    fn a_tie_reaches_across_plays_and_lets_go_when_nothing_takes_it_up() {
        let song = song("song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst choir vol 12 legato on\n  1: A3 x4\npattern q bars 1 grid 4\nlane voice1 inst choir vol 12 legato on\n  1: D4 x2\n  3: - x2\npattern r bars 1 grid 4\nlane voice1 inst organ legato on\n  1: D4 x4\n");
        let mut stencils = Stencils::default();
        let mut run = |name: &str| crate::render::press(&song, song.pattern(name).unwrap(), &mut stencils).unwrap().stereo.unwrap();
        let (p, q) = (run("p"), run("q"));
        let joined: Vec<[i16; 2]> = p.iter().chain(&q).copied().collect();
        assert!(quietest(&joined, p.len()) > quietest(&joined, 20_000) / 2.0, "the choir sings straight across the barline into the next play");
        assert!(q[32_000..].iter().all(|s| *s == [0, 0]), "the tied note still keys off before its written rest");
        let mut fresh = Stencils::default();
        crate::render::press(&song, song.pattern("p").unwrap(), &mut fresh).unwrap();
        let moved = crate::render::press(&song, song.pattern("r").unwrap(), &mut fresh).unwrap().stereo.unwrap();
        let alone = crate::render::press(&song, song.pattern("r").unwrap(), &mut Stencils::default()).unwrap().stereo.unwrap();
        assert_eq!(moved[RELEASE as usize + 8..], alone[RELEASE as usize + 8..], "a different instrument can't take the tie: the held choir is let go and the organ starts fresh");
        assert!(crate::render::Stencils::tail(&fresh).is_some_and(|t| t.ms < 1_000.0), "a song's end lets go of anything still held");
    }

    fn refused(text: &str) -> RenderError {
        let song = song(text);
        let mut stencils = Stencils::default();
        song.setlist.iter().find_map(|cue| crate::render::press(&song, song.pattern(&cue.pattern).unwrap(), &mut stencils).err()).unwrap_or_else(|| panic!("{text} should be refused"))
    }

    #[test]
    fn noises_share_one_clock_however_they_come_to_overlap() {
        let written = refused("song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst noise\n  1: C6 x4\nlane voice2 inst noise\n  1: C2 x4\n");
        assert_eq!(written.to_string(), "lane voice2, at 1.1: this noise wants the 62.5 hz clock while lane voice1's noise at 1.1 holds the 1.0 khz one; the chip has one noise clock, so noises that sound at once have to share it");
        // a one-slot note at tempo 255, grid 255 keys off halfway and its release reaches past the next note's start
        let released = refused("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst noise\n  1: C7 x1\nlane voice2 inst noise\n  2: C2 x1\n");
        assert!(matches!(released, RenderError::Card { breach: profile::Breach::Clock { .. }, .. }), "{released}");
        let across = refused("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst noise\n  255: C7 x1\npattern q bars 1 grid 255\nlane voice2 inst noise\n  1: C2 x1\nplay\n  p\n  q\n");
        assert!(matches!(across, RenderError::Card { breach: profile::Breach::Clock { .. }, .. }), "a release that rings into the next play still holds the clock: {across}");
        // a held noise whose sustain has drained to silence lets go of the clock, though it stays keyed on
        let drained = song("song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst noise adsr 15,7,0,31\n  1: C7 x4\nlane voice2 inst noise\n  2: C2 x1\n");
        assert!(crate::render::press(&drained, &drained.patterns[0], &mut Stencils::default()).is_ok());
        let held = refused("song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst noise\n  1: C7 x4\nlane voice2 inst noise\n  2: C2 x1\n");
        assert!(matches!(held, RenderError::Card { breach: profile::Breach::Clock { .. }, .. }), "one that still sounds holds it: {held}");
        let agreed = song("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst noise\n  1: C7 x1\nlane voice2 inst noise\n  2: C7 x1\n");
        assert!(crate::render::press(&agreed, &agreed.patterns[0], &mut Stencils::default()).is_ok());
    }

    #[test]
    fn a_noise_too_brief_for_its_attack_or_faded_to_nothing_leaves_the_clock_alone() {
        let duet = |first: &str| song(&format!("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst noise{first}\nlane voice2 inst noise\n  200: C2 x9\n"));
        let heard = |first: &str| crate::render::press(&duet(first), &duet(first).patterns[0], &mut Stencils::default()).map(|p| p.stereo);
        let alone = heard("");
        for quiet in [" adsr 0,7,7,0\n  200: C7 x9", " vol 0\n  200: C7 x9"] { assert_eq!(heard(quiet), alone, "{quiet}"); }
        assert!(heard("\n  1: C7 x209 vol 1 fade").is_ok(), "the last sixteenth of a vol 1 fade rounds to volume 0");
        assert!(heard("\n  200: C7 x9").is_err() && heard("\n  1: C7 x209 vol 1").is_err());
    }

    #[test]
    fn a_chain_carried_over_the_barline_keys_off_as_one_note() {
        let song = song("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst organ legato on\n  247: C4 x9\npattern q bars 1 grid 255\nlane voice1 inst organ legato on\n  1: C4 x1\n  2: E4 x3\n");
        let mut stencils = Stencils::default();
        crate::render::press(&song, &song.patterns[0], &mut stencils).unwrap();
        let q = crate::render::press(&song, &song.patterns[1], &mut stencils).unwrap().stereo.unwrap();
        let rest = 473;
        assert!(q[rest - 60..rest].iter().any(|s| *s != [0, 0]) && q[rest..].iter().all(|s| *s == [0, 0]), "four slots are too short to release in, and the chain they end isn't");
        assert_eq!(stencils.silences(), []);
    }

    #[test]
    fn an_opening_is_the_first_samples_of_the_whole_play() {
        let song = song("song \"s\" tempo 120 profile snes echo 64ms\npattern p bars 1 grid 4\nlane voice1 inst harp echo on\n  1: C4 x4\n");
        let whole = press(&song, &song.patterns[0], &mut None).unwrap();
        assert_eq!(opening(&song, &song.patterns[0], &mut None, 1_600).unwrap(), whole[..1_600]);
        assert_eq!(opening(&song, &song.patterns[0], &mut None, 1 << 40).unwrap(), whole);
    }

    #[test]
    fn every_release_carried_into_the_next_play_holds_the_clock() {
        let both = refused("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst noise\n  255: C7 x1\nlane voice2 inst noise\n  255: C7 x1\npattern q bars 1 grid 255\nlane voice2 inst noise\n  1: C2 x1\nplay\n  p\n  q\n");
        assert!(matches!(&both, RenderError::Card { breach: profile::Breach::Clock { lane, .. }, .. } if lane == "voice1"), "voice2 struck again cuts its own release, but voice1's still rings: {both}");
        let replaced = song("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst noise\n  1: C7 x1\n  2: C2 x1\nlane voice2 inst noise\n  2: C2 x1\n");
        assert!(crate::render::press(&replaced, &replaced.patterns[0], &mut Stencils::default()).is_ok(), "a release cut short by its own voice's next note holds nothing");
    }

    #[test]
    fn a_fade_held_into_the_next_play_is_silent_there() {
        let song = song("song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst organ vol 15 legato on adsr 15,7,7,0\n  247: C4 x9 fade\npattern q bars 1 grid 4\nplay\n  p\n  q\n");
        let mut stencils = Stencils::default();
        crate::render::press(&song, &song.patterns[0], &mut stencils).unwrap();
        let q = crate::render::press(&song, &song.patterns[1], &mut stencils).unwrap().stereo.unwrap();
        assert!(q.iter().all(|s| *s == [0, 0]), "the fade reached nothing at the end of p, so q hears no release");
    }

    #[test]
    fn a_tie_takes_up_the_new_lane_s_echo() {
        let song = song("song \"s\" tempo 120 profile snes echo 64ms feedback 0 wet 100\npattern p bars 1 grid 4\nlane voice1 inst organ legato on\n  1: C4 x4\npattern q bars 1 grid 4\nlane voice1 inst organ legato on echo on\n  1: C4 x1\n  2: - x3\nplay\n  p\n  q\n");
        let mut stencils = Stencils::default();
        crate::render::press(&song, &song.patterns[0], &mut stencils).unwrap();
        let q = crate::render::press(&song, &song.patterns[1], &mut stencils).unwrap().stereo.unwrap();
        assert!(q[16_000..17_500].iter().any(|s| *s != [0, 0]), "the tied note sends to the echo the moment its lane says so, so its repeat rings past its end");
    }

    #[test]
    fn a_fade_is_silent_from_its_key_off() {
        let out = heard_at(" tempo 120", "pattern p bars 1 grid 128\nlane voice1 inst noise vol 15\n  1: C7 x2 fade\n");
        let off = 744;
        assert!(out[..off].iter().any(|s| *s != [0, 0]));
        assert!(out[off..].iter().all(|s| *s == [0, 0]), "the last fade step is written as the key-off lands");
    }

    #[test]
    fn a_glide_lands_on_its_own_sample() {
        let glide = Contour::Glide { from: 60.0, to: 61.0, start: 0, land: 534 };
        assert!(glide.turns(534) && !glide.turns(533) && !glide.turns(528));
        assert_eq!(glide.at(534), 61.0);
    }

    fn heard_at(head: &str, body: &str) -> Vec<[i16; 2]> {
        let song = song(&format!("song \"s\"{head} profile snes\n{body}"));
        press(&song, &song.patterns[0], &mut None).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn the_same_score_presses_the_same_bytes() {
        let text = "lane voice1 inst flute echo on\n  1: C5 x2 vib 30ct 5hz\n  3: E5 x2 from C5\nlane voice2 inst harp pan -3\n  1: C4 x4 arp 0,4,7\nlane voice7 inst noise\n  1: C6 x1 fade\nlane voice8 inst kit\n  2: D3 x1\n";
        assert_eq!(heard(" echo 96ms", text), heard(" echo 96ms", text));
    }
}
