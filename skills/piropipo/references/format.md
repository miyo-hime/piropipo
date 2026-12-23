# the .piro format

one hard rule explains everything else: **a note's position is always written down, never
derived.** every note says where it starts and how long it rings, so a wrong length stays
a local mistake and the checker can verify each line on its own.

## a complete file

```
song "first light" tempo 112 profile nes

pattern main bars 2 grid 16

lane pulse1 duty 25
  1.1:  E5 x2
  1.3:  G5 x2
  1.5:  B5 x4
  1.9:  A5 x2
  1.11: G5 x2
  1.13: - x4          ; rest, written out so the bar is fully accounted for
  2.1:  E5 x8
  2.9:  D5 x8

lane pulse2 duty 50
  1.1: E4 x8
  1.9: C4 x8
  2.1: B3 x16

lane triangle
  1.1: E2 x8
  1.9: A2 x16         ; rings across the barline, ends mid bar 2
  2.9: B2 x8
```

`tempo` is quarter-note BPM, and a bar is four beats unless its pattern says otherwise:
`pattern verse bars 2 beats 7 grid 14` makes every bar of verse seven beats long - a true
7/8 with half-beat slots. `beats` is a whole number from 1 to 32, default 4, and the play
block mixes meters freely since each pattern carries its own. `grid` keeps its one meaning
either way: pure time resolution of the bar. (a few beats/grid pairs slice finer than the
renderer's note lengths can express; those are refused at render time with the finest grid
that fits named.)

line-based, one thing per line: a directive (`song`, `pattern`, `lane`, `play`) or a note.
comments start with `;` and run to end of line. that's the whole syntax; there is nothing
to quote or escape inside a lane.

## positions

a position is `bar.slot`, both 1-indexed. **these are two integers with a dot between
them, not a decimal number**: `1.10` is bar 1 slot 10, and it comes after `1.5`. slot 0,
or any slot above the pattern's grid, is an error naming the lane and bar.

a bare slot (`5:` instead of `1.5:`) means bar 1. fine for one-bar jingles; multi-bar
music reads better with the full form everywhere.

`grid` is how many slots a bar divides into. `grid 16` in 4/4 means a slot is a sixteenth
note. the grid is time resolution only; it has no effect on tempo.

## lengths

`xN` is how many slots the note rings. rules, all checked:

- a length **may cross a barline**. a half note tied to a quarter is just `x12`; there is
  no tie syntax because a length already is one.
- a note may **not** run past the end of its pattern, and that includes ringing on into
  whichever pattern plays next. each pattern is a closed box.
- two notes in the same lane may **not** overlap. a lane is one voice.
- on NES voices, two back-to-back notes at the same pitch are **inaudible as two**: the
  chip has no attack, so they render sample-identical to one held note. `piro check` flags
  these with a `merged-notes` warning (advisory, never an error). to hear a retrigger,
  articulate it: a one-slot rest, a `vol` change, a `duty` flip, or a `fade` on the earlier
  note (effects DO restart per note). SNES voices key-on every note (the ADSR attack makes
  the re-strike audible) unless the lane is `legato on`, which asks for the tie by name -
  so this warning never fires there.

## rests

you never have to write a rest; a gap in the slots is silence. but you *may* write one,
with `-` in the pitch position (`1.13: - x4`). the reason to bother: the note after a gap
is where positions get miscomputed, because the gap has no line of its own. writing the
rest out gives the arithmetic a visible anchor.

## pitch

scientific pitch notation, C4 is middle C. sharps with `#` (`C#4`), flats with `b`
(`Db4`), same note. range limits come from the active profile: the checker knows an NES
pulse plays C2 through B7 and a triangle C1 through B6, and says so per note.

## lanes

the profile defines which lanes exist and what they can do. three profiles exist: `nes`
(the default, true hardware ranges), `nes-free` (the same four voices stretched to the
engine's wider edges - pulses A1 through G#8, triangle A0 through G#7), and `snes` (eight
sample voices, their own section below). the nes two have `pulse1`, `pulse2`, `triangle`,
`noise`. parameters follow the lane name (`lane pulse1 duty 25 vol 9`). a lane appears at
most once per pattern, and lanes you don't use can be omitted.

on `nes`, the pulses take `duty` (12.5, 25, 50, or 75) and `vol` (0 to 15, default 10),
the noise takes `vol`, and the triangle takes nothing: it has no volume, it's either on
or off.

## effects

effects are extra words after the length. they belong to that one note, their order on
the line means nothing, and every one starts with a keyword:

| effect | spelling | example |
|---|---|---|
| vibrato | `vib <N>ct <N>hz [<N>ms]` | `G5 x12 vib 20ct 6hz 250ms` |
| arpeggio | `arp <off>,<off>,...` | `A3 x16 arp 0,3,7` |
| slide | `from <PITCH>` | `C5 x8 from A4` |
| duty | `duty <width>` | `B4 x8 duty 12.5` |
| volume | `vol <0-15>` | `C5 x4 vol 5` |
| fade | `fade` | `A4 x16 vol 12 fade` |

```
lane pulse1 duty 25 vol 9
  1.1:  E5 x4 vib 20ct 6hz 125ms
  1.5:  G5 x4 duty 12.5
  1.9:  C5 x4 from A4
  1.13: B4 x4 vol 13 fade
  2.1:  A4 x8 arp 0,4,7 vol 7
```

- **vib** shakes the pitch. depth is in cents (peak, not peak-to-peak), rate in hertz,
  delay in milliseconds and optional. units are case-blind (`6Hz` parses fine). the chip's
  rates are 20 Hz divided by a whole number (20, 10, 6.667, 5, 4, ...), so you get the
  nearest one, and an ask more than 25% from every rate is an error naming the two
  around it. the delay rounds to the nearest 1/60 s frame and tops out at 4250 ms. a
  delay that meets or outlasts the note is an error, since that vibrato would never start.
- **the cents are an ask, not a promise.** the chip bends its period register, so depth
  compiles to whole register ticks, and one tick is a different number of cents on every
  pitch (it also climbs further than it falls). a depth that rounds to zero ticks, needs
  more than 255, or would drive the register through zero is an error. the checker
  range-checks the swing the rounded depth *really* makes, both edges, and `piro check`
  reports both.
- **arp** cycles semitone offsets from the written note, about 60 steps a second. at
  least two offsets, signed, repeats allowed; the 0 is a habit, not a rule (`arp 4,7`
  cycles only +4 and +7, never sounding the written pitch itself). the steps always
  add up to exactly the written length, and every offset has to get at least one step.
  the achieved rate is reported, and outside 45 to 75 steps a second it's an error saying
  what this tempo can do. some tempos can't arp at all, and the error says that too.
- **from** is a slide, and the pitch column holds where it lands: `C5 x8 from A4` scoops
  up from A4 into C5. the walk is chromatic, a semitone per step at the arp's pace, and
  the target holds everything after. a note too short for every step plus a hold of the
  target is an error naming a length that fits. `from` its own pitch goes nowhere and is
  refused.
- **duty** swaps the pulse width for this note only (same widths as the lane param).
  pulses only.
- **vol** sets this note's volume, 0 to 15, over the lane's default. pulses and noise.
- **fade** ramps from the note's starting volume (its `vol`, or the lane's) down to 0,
  and the last frame that sounds is the 0. the note has to span at least 2 frames.
  pulses and noise.

the rules between them:

- one pitch effect per note: `vib`, `arp`, or `from`. two is an error naming both.
- `vol`, `duty`, and `fade` stack with anything. on an `arp` or `from`, each step holds
  one volume along the fall, so the fade's granularity is the step's (about 60 a second,
  coarser on a slow slide's walk). a fading arp's final step is silent, the way a plain
  fade's final frame is.
- effects on a rest are an error. a rest has nothing to bend, shake, or fade.
- the noise lane refuses `vib`, `arp`, and `from` (its pitch is a timer setting), and
  the triangle refuses `vol` and `fade`.
- nothing leaks: the note after an effect plays with the lane's own duty, volume, and
  steady pitch. (the one thing that does carry between notes is the oscillator's phase,
  so neighboring samples can shift when an earlier note changes - pitch, volume, and duty
  still never leak.)
- every pitch an effect reaches is checked against the profile like a written note: both
  vibrato edges, every arp offset, the slide's departure. with a `play` transpose, that
  check (and the cents-to-ticks rounding) runs again for each transposed play.
- on the nes cards a song holds 128 different vibratos and 128 different fades. reusing the
  same settings is free; the 129th distinct one is an error. the snes has no such limit.

## the song order

with one pattern, the file is the song. with several, a `play` block says what plays when:

```
play
  intro
  main
  main
  bridge +3
  main
```

pattern names, top to bottom, and that's the song. the block can sit anywhere in the file
(patterns declared further down are fine) and runs until the next `pattern` line. leave it
out and the patterns play once each, in the order they're written.

- **a repeat is the name written again.** there is no count sugar like `main x2`.
- **`+N` / `-N` after a name transposes that play by N semitones.** only the pitched
  lanes move (pulses and triangle); the noise lane stays exactly as written.
- transposed notes are checked against the profile all over again. if `bridge +3` pushes
  a note past the top of the pulse range, that's an error naming the note, the pattern,
  and the play line. nothing gets clamped.
- a song tops out at 10 minutes of rendered time, counting every play, repeats included.
- a pattern the play block never names doesn't render and costs nothing against the cap -
  but its notes still answer to the profile. an unplayable note is an error wherever it's
  written.
- pattern names are single words. the directive words themselves (`play`, `song`, `lane`,
  `pattern`) can't be listed in a play block, so don't name a pattern after them.

there are no sections or loop markers; the flat play list is the whole structure.

## the snes card

`profile snes` swaps the four nes channels for the super famicom's sound chip: eight voices
that each play a sample, at the chip's own 32 khz, in stereo. the grid is the same grid;
what changes is what a lane is.

```
song "hearth" tempo 88 profile snes echo 176ms feedback 35 wet 35

pattern a bars 1 grid 16

lane voice1 inst flute vol 12 echo on
  1.1: F#5 x6
  1.7: A5 x2
  1.9: D6 x8 vib 20ct 5hz 300ms

lane voice2 inst harp vol 11 pan -5 echo on
  1.1: A3 x4
  1.5: F#4 x4
  1.9: A3 x4
  1.13: F#4 x4

lane voice6 inst pizz vol 15
  1.1: D2 x6
  1.7: - x2
  1.9: A1 x6
  1.15: - x2

lane voice8 inst kit vol 10
  1.1: - x4
  1.5: D#3 x4
  1.9: - x4
  1.13: D#3 x4
```

the lanes are `voice1` through `voice8`, all alike: what a voice sounds like is the
instrument its lane loads, so the same lane can be a flute in one pattern and a bell in the
next. a lane takes:

- `inst <name>` - required. the bank is below; anything else is an error that lists it.
- `vol` - 0 to 15, default 10. every pitched sample in the bank is pressed to the same
  loudness over its first quarter second, so `vol 10` is about as loud on any of them.
- `pan` - -8 (left) through 0 (centre) to 8 (right).
- `echo on` - sends the voice to the echo (off by default).
- `adsr A,D,S,R` - overrides the instrument's envelope, in the chip's own register units
  (attack 0-15, decay 0-7, sustain level 0-7, sustain release 0-31). 15,7,7,0 is an instant
  attack held at full.
- `legato on` - a note that starts the moment the last one ends takes over its voice
  instead of striking it again: the pitch moves, the envelope carries on. it reaches across
  patterns (the lane's last note ending on the pattern's last slot ties into the next play's
  `1.1`, if that lane is legato on the same instrument) and across a `--loop`. pitched
  instruments only.

the echo is the chip's, one for the whole song, set on the song line: `echo` is the delay,
16ms to 240ms in steps of 16; `feedback` (-100 to 100, default 30) and `wet` (0 to 100,
default 35) are percents. without `echo` there is none, and `feedback` or `wet` alone are
errors. the nes cards refuse all three.

### the bank

every sample is made by piro's own recipes: partials, plucked delay lines, filtered noise.
none of it comes from a game or a soundfont.

| inst | plays | sounds like |
|---|---|---|
| `flute` | C4-C7 | breath, then a pure body; the lead |
| `ocarina` | C4-C7 | nearly a sine |
| `harp` | C3-C7 | a plucked string that rings about two seconds |
| `pizz` | E1-E4 | a plucked low string, short |
| `musicbox` | C4-C8 | a bright tine that rings out |
| `epiano` | C3-B6 | electric piano |
| `strings` | G2-F#6 | an ensemble of three, swelling in over 160 ms |
| `accordion` | C3-B6 | two reeds tuned a little apart |
| `choir` | C3-C6 | "aah", swelling in over a quarter second |
| `organ` | C2-B6 | drawbars |
| `bass` | C1-C4 | round, slowly fading |
| `bell` | G2-C6 | a church bell |
| `kit` | any | the letter picks the drum: C kick, C# rim, D snare, D# brush, E frame drum, F tom, F# hat, G shaker, G# sleigh bells, A ting. the octave is ignored, and A# and B are empty |
| `noise` | any | the chip's noise; the pitch picks the nearest of its 31 noise clocks, octave included. under about 1 khz (below C6) the clock's steps are audible, a crackle rather than a hiss: wind and breath want C7 or higher |

### what's different on the snes

- **vib** swings the cents you ask, both ways alike: the pitch register has 14 bits, far
  finer than the nes one. a depth too small to turn even that is an error naming the least
  that would. the rates round the same way as on nes. a delay that outlasts the held time
  before the key-off is an error, since the vibrato would never start.
- **arp** keeps the nes pacing (and check's rules for it). it moves the pitch only; the
  note is struck once.
- **from** is a glide, not a stepped walk, on the same schedule: it lands where the nes
  walk would have.
- **fade** runs the voice's volume down to 0 by the note's key-off.
- **duty** doesn't exist here. tone colour is the instrument.
- the kit and the noise take `vol` and `fade` and nothing that bends a pitch.
- **every note is struck**, unless its lane is `legato on`: a new note restarts the
  envelope, so `strings` swells again on each one. pads, choirs and slow lines want legato.
  on a legato lane, two back-to-back notes at the same pitch sound as one.
- **the release is short.** a key-off fades the voice in about 8 ms, and piro keys off one
  release before the written end, so a rest is silent from its first sample. a note under
  16 ms keys off halfway and lets its release spill past its end. a legato chain keys off as
  the one long note it sounds like, however short its last note is; one held over a barline
  that the next play doesn't take up is let go there, and spills. long tails come from the
  echo or from an instrument that decays on its own (harp, bell).
- a low note can sit up to about 1.6 cents off concert: the pitch register's last step.

### what check holds the snes to

- **range** per instrument, the table above, for written notes and everything an effect
  reaches.
- **sound ram.** the chip has 64 kb, and a song has to fit: each sample it plays (once,
  however many lanes load it), each drum the kit actually strikes, the echo buffer (2 kb
  per 16 ms of delay), and 8 kb for the driver and the song. over that is an error naming
  every item and its size; check reports the spend either way.
- **one noise clock.** two noises sounding at once must ask for the same clock; one at
  `vol 0` asks for nothing. for music that plays, check asks the chip itself: a release that
  rings past a short note's end counts, across plays too, a voice struck again cuts its own,
  and a note over before its attack ever rises doesn't count. a pattern that never plays is
  held to its written notes.
- **legato-fades** (a warning): the chip played a tied note as silence, because the
  instrument's envelope ran out partway through the chain. it names the note that goes quiet.

the report grows a `chip` block: the sound ram spend, the echo, and the **tail** - how
long the chip keeps ringing after the last sample of the file, measured for ten seconds at
most (`capped` is true when it was still ringing then). a song that ends while the
echo still rings loud enough to hear (a tail that peaks above -40 dbfs) gets a `tail-cut`
warning. if the game loops it, render with
`piro track --loop` (and `piro check --loop`): the song plays through the chip twice and
the second pass is kept, so the end's echo is already sounding at the start and the loop
has no seam. a song that ends for good should write rests at the end and let it ring out.

`--events` adds `inst`, `pan` and `echo` to every snes note, `drum` on the kit, and
`noise_clock_hz` on the noise.

## what `piro check` promises

every error names the lane, the bar, and the slot, in the same `bar.slot` syntax you
write. the checker also prints each note's computed end position, so a seam like "does
the bass stop exactly where the next note starts" is checkable by eye without doing the
carry yourself.

effects get the same treatment: for every vibrato it reports the rate and delay you
actually got and both real swings in cents (once per transposed play), and for every arp
its step count and steps a second.

beyond the lint, check measures the render - these are the ears:

- **stats**: the headline (duration, peak dbfs, saturated samples), whole-song rms, and
  `sections` - one entry per play in song order, with the pattern name, which play of it
  (`play` counts "the nth time this pattern plays", not the play-block line), its
  transpose, its `beats` and `grid`, the source `line` of its pattern header, its start
  and end in seconds and in exact wav samples, its `lanes` (each lane header's name and
  source line, in written order), and per-bar rms/peak. on the snes rms is the mean power of
  both channels. a hard-panned voice still reads about 3 db lower than centered (center
  plays through both speakers), but the measurement never loses a voice the way a
  single-channel read would. `sounding_percent` gives each
  lane's sounding share per pattern and over the whole song. `--summary` cuts everything
  back to the headline plus warnings, in both json and `--human`, so the sections table
  goes with it.
- **the harmony advisory**: sustained harsh intervals (minor 2nd, major 7th, tritone at
  any octave spread) held 3/4 of a beat or longer between pitched lanes, each with its
  span, lane pair, interval, and a strong-beat tag (beats 1 and 3 in common time; only
  the downbeat in other meters, since a 7 could group 2+2+3 or 3+2+2). arps count as
  their whole sounding chord (a pitch class already spelled inside the other lane's arp
  chord is skipped, since you wrote that chord on purpose), slides count from where they
  land, vibrato counts as its written pitch, muted notes count as nothing. it is an
  advisory, never an error: a deliberate clash is music, and this section cannot fail a
  check.
- **`--events`**: every note as it plays, in song order with transposes applied - pitch
  as heard (the noise lane reports its bare letter), `bar.slot` span, start and end in
  seconds AND in exact wav samples, volume and duty as the note plays them (the lane's
  setting unless the note overrides it; duty is null off the pulses), source line, and
  the note's effects with their achieved values. written rests (`- xN`) come in a
  separate `rests` list on the same clock and in the same order, each with its span,
  times, samples, and source line, so silence that was written can be drawn as such and
  anything that only wants sounding notes reads `events` and never sees one. json only
  (`--human` just counts them). pairs with `--summary` for a lean payload, but the lean
  payload carries no `sections`: run without `--summary` when you need section
  boundaries or lane header lines. built for visualizers and anything else that draws or
  analyzes a piece without re-parsing the score.

"end" always means **the last slot the note rings in**, inclusive. a note at `1.9` with
`x16` rings through `2.8`, and the next note may start at `2.9`. a perfect seam is
end + 1 = next start, never end = next start. samples count the other way: an
`end_sample` is the first sample *after* the note or section, so at a seam it equals the
next one's `start_sample`, and the sections tile the wav without a gap.

notes within a lane may be written in any order (the checker sorts; position is truth,
line order is convenience), and pattern names are unique per file.

## sketches: positions without the counting

the rule at the top of this file - a position is always written, never derived - is about
the `.piro` file, not about your hands. a **sketch** is the same file with positions left
off the note lines: each lane's notes simply follow each other from `1.1`, `- xN` rests
included, and `piro sketch song.sketch` places every note and writes the positioned
`.piro` beside it. a positioned line mid-flow (`2.5: C4 x2`) anchors the lane there,
forward only - skipping silence is fine, rewinding over placed notes is an error that says
where the next free slot is. sketch validates exactly one thing, that each lane fits its
pattern; everything after a note's length passes through untouched, and every sketch line
becomes the same-numbered `.piro` line, so `piro check` on the output points straight back
into the sketch. overlaps are impossible by construction.
