use serde_json::Value;
use std::io::Write;
use std::process::{Command, Output, Stdio};

const SILENT_FIRST: &str = "song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst noise vol 0\n  1: C6 x4\nlane voice2 inst noise\n  1: C2 x4\n";

const SILENT_LAST: &str = "song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst noise\n  1: C6 x4\nlane voice2 inst noise\n  1: C2 x4 vol 0\n";

const BOTH_HEARD: &str = "song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst noise\n  1: C6 x4\nlane voice2 inst noise\n  1: C2 x4\n";

const SHELVED: &str = "pattern ding bars 1 grid 4\nlane voice1 inst organ\n  1: C4 x1\nplay\n  ding\n";

const WHOLE: &str = "song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst organ legato on\n  1.1: C4 x9\n";

const SPLIT: &str = "song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst organ legato on\n  1.1: C4 x8\n  1.9: C4 x1\n";

const SPILLS: &str = "song \"s\" tempo 255 profile snes\npattern p bars 1 grid 255\nlane voice1 inst organ legato on\n  1.1: C4 x8\n  1.9: E4 x3\n  1.12: - x244\n";

// struck cold, head's decay drops the organ to an eighth and the sustain drains it by 1.2. tied in from tail it is past its decay and drains from full
const WARMS_UP: &str = "song \"s\" tempo 120 profile snes\npattern head bars 1 grid 4\nlane voice1 inst organ legato on adsr 15,7,0,14\n  1: C4 x1\n  2: D4 x1\n  3: - x2\npattern tail bars 1 grid 4\nlane voice1 inst organ legato on\n  1: - x2\n  3: E4 x2\n";

const DRAINS: &str = "song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst organ legato on adsr 15,7,7,20\n  1: C4 x2\n  3: E4 x2\n";

const CARRIED: &str = "song \"s\" tempo 120 profile snes\npattern head bars 1 grid 64\nlane voice1 inst organ legato on adsr 0,7,7,0\n  1: C4 x1\npattern tail bars 1 grid 4\nlane voice1 inst organ legato on\n  1: C4 x4\n";

const ENDLESS: &str = "song \"s\" tempo 120 profile snes echo 240ms feedback 100 wet 100\npattern p bars 1 grid 4\nlane voice1 inst organ echo on\n  1: C4 x1\n";

const HARD_LEFT: &str = "song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst organ pan -8\n  1: C4 x4\n";

// 65,543 bytes, seven more than the chip has
const SEVEN_OVER: &str = "song \"s\" tempo 120 profile snes echo 240ms\npattern p bars 1 grid 16\nlane voice1 inst strings\n  1: C4 x1\nlane voice2 inst kit\n  1: D4 x1\n  2: E4 x1\n  3: F4 x1\n  4: G4 x1\n  5: G#4 x1\n  6: A4 x1\n";

fn fed(mut command: Command, stdin: &[u8]) -> Output {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("the command should spawn");
    // a refused or killed piro closes this pipe before the score is through
    let _ = child.stdin.take().expect("stdin is piped").write_all(stdin);
    child.wait_with_output().expect("piro should finish")
}

fn piro(args: &[&str], score: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_piro"));
    command.args(args);
    fed(command, score.as_bytes())
}

fn check(args: &[&str], score: &str) -> Value {
    let out = piro(&[&["check"], args, &["-"]].concat(), score);
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

fn wav(name: &str, args: &[&str], score: &str) -> Vec<u8> {
    let dest = std::env::temp_dir().join(format!("piro-tuning-{name}-{}.wav", std::process::id()));
    let out = piro(&[&["track", "-", "-o", dest.to_str().expect("the temp dir is utf-8")], args].concat(), score);
    assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stdout));
    let bytes = std::fs::read(&dest).expect("track wrote its wav");
    std::fs::remove_file(&dest).ok();
    bytes
}

fn frames(wav: &[u8]) -> Vec<[f64; 2]> {
    let samples: Vec<f64> = hound::WavReader::new(wav).expect("track writes a wav").into_samples::<i16>().map(|s| f64::from(s.expect("a whole sample"))).collect();
    samples.as_chunks::<2>().0.to_vec()
}

fn remarks<'r>(report: &'r Value, code: &str) -> Vec<&'r Value> { ["warnings", "errors"].iter().filter_map(|k| report[k].as_array()).flatten().filter(|r| r["code"] == code).collect() }

fn number(value: &Value) -> f64 { value.as_f64().unwrap_or_else(|| panic!("{value} should be a number")) }

#[test]
fn a_silent_noise_never_holds_the_clock_against_one_you_hear() {
    let shelf = |score: &str| format!("{score}{SHELVED}");
    for clash in [BOTH_HEARD.to_owned(), shelf(BOTH_HEARD)] { assert_eq!(remarks(&check(&[], &clash), "noise-clock-clash").len(), 1, "two noises you can hear still clash:\n{clash}"); }
    for quiet in [SILENT_FIRST.to_owned(), SILENT_LAST.to_owned(), shelf(SILENT_FIRST), shelf(SILENT_LAST)] {
        let told = check(&[], &quiet);
        assert!(told["ok"] == true && remarks(&told, "noise-clock-clash").is_empty(), "one of these is at vol 0:\n{quiet}{}", told["errors"]);
    }
    let alone = SILENT_LAST.split("lane voice2").next().expect("a split has a head");
    assert!(wav("noise-duo", &[], SILENT_LAST) == wav("noise-alone", &[], alone), "the silent noise set the clock the audible one runs on");
}

#[test]
fn a_legato_note_split_in_two_lets_go_when_the_whole_note_would() {
    assert!(remarks(&check(&[], SPLIT), "legato-fades").is_empty(), "a chain let go at its own key-off has not faded");
    let (whole, split, spills) = (frames(&wav("whole", &[], WHOLE)), frames(&wav("split", &[], SPLIT)), frames(&wav("spills", &[], SPILLS)));
    // slots at this tempo and grid run 118 samples and a bit: E4 starts on 945 and the rest on 1300
    let low = frames(&wav("one-pitch", &[], &SPILLS.replace("E4", "C4")));
    assert!(spills[945..1_044] != low[945..1_044], "the tie still moves up to E4");
    assert_eq!(whole.len(), split.len());
    let strays = whole.iter().zip(&split).filter(|(a, b)| a != b).count();
    let spilled = spills[1_300..].iter().filter(|f| **f != [0.0, 0.0]).count();
    assert_eq!((strays, spilled), (0, 0), "samples where C4 x8 tied into C4 x1 strays from C4 x9, and samples C4 x8 tied into E4 x3 spills into the rest after it");
}

#[test]
fn a_loop_never_reports_a_fade_only_its_thrown_away_pass_heard() {
    assert_eq!(remarks(&check(&[], WARMS_UP), "legato-fades").len(), 1, "from a cold chip the tie at 1.2 does fade");
    assert!(!remarks(&check(&["--loop"], DRAINS), "legato-fades").is_empty(), "a chain the kept pass plays as silence is still told");
    let kept = frames(&wav("loop", &["--loop"], WARMS_UP));
    let quietest = kept[16_000..31_000].chunks(500).map(|w| w.iter().map(|f| f[0].abs()).fold(0.0, f64::max)).fold(f64::MAX, f64::min);
    assert!(quietest > 1_000.0, "the kept pass plays 1.2 throughout, never under {quietest}");
    let told = check(&["--loop"], WARMS_UP);
    assert!(remarks(&told, "legato-fades").is_empty(), "{}", told["warnings"]);
}

#[test]
fn a_lane_the_tie_carries_is_not_called_silent() {
    assert_eq!(remarks(&check(&[], CARRIED), "silent-lane").len(), 1, "from a cold chip head really is silent");
    let muted = CARRIED.replace("legato on adsr 0,7,7,0", "legato on adsr 0,7,7,0 vol 0").replace("pattern tail", "lane voice2 inst organ vol 15\n  1: E4 x64\npattern tail");
    let told = check(&["--loop"], &muted);
    assert!(number(&told["stats"]["sections"][0]["peak_dbfs"]) > -18.0, "voice2 is loud all through head");
    assert_eq!(remarks(&told, "silent-lane").iter().map(|r| (&r["pattern"], &r["lane"])).collect::<Vec<_>>(), [(&"head".into(), &"voice1".into())], "a tie can't carry a lane at vol 0, however loud the lane beside it");
    for (args, score, head) in [(&["--loop"][..], CARRIED.to_owned(), 0), (&[][..], format!("{CARRIED}play\n  tail\n  head\n"), 1)] {
        let told = check(args, &score);
        assert!(number(&told["stats"]["sections"][head]["peak_dbfs"]) > -18.0, "voice1 is all head plays, and it sounds");
        assert!(remarks(&told, "silent-lane").is_empty(), "{args:?}: {}", told["warnings"]);
    }
}

#[test]
fn a_vibrato_that_starts_after_the_key_off_is_refused() {
    let note = |legato: &str, marks: &str, next: &str| format!("song \"s\" tempo 120 profile snes\npattern p bars 1 grid 96\nlane voice1 inst organ{legato}\n  1.1: C4 x1{marks}\n{next}");
    assert_eq!(check(&[], &note("", " vib 100ct 5hz", ""))["ok"], true, "with no delay it starts in time");
    let tied = |marks: &str| note(" legato on", marks, "  1.2: C4 x4\n");
    assert!(wav("tied-shaken", &[], &tied(" vib 100ct 5hz 17ms")) != wav("tied-plain", &[], &tied("")), "a note tied onward has no key-off, so its late vibrato is heard");
    let told = check(&[], &note("", " vib 100ct 5hz 17ms", ""));
    let refused = remarks(&told, "vibrato-never-starts");
    assert!(told["ok"] == false && refused.len() == 1, "17 ms lands past this note's key-off: {told}");
    assert_eq!((&refused[0]["lane"], &refused[0]["at"], &refused[0]["line"]), (&"voice1".into(), &"1.1".into(), &4.into()));
    assert!(refused[0]["message"].as_str().is_some_and(|m| m.contains("vibrato")), "{}", refused[0]);
}

#[test]
fn a_vibrato_too_shallow_to_move_the_register_is_refused() {
    let note = |pitch: &str, marks: &str| format!("song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst organ\n  1: {pitch} x1{marks}\n");
    // no one depth in cents divides these: 0.3 turns A5's register from 7209 to 7210, and 0.5 leaves C#2's on 568
    for (pitch, cents) in [("D2", "1"), ("A5", "0.3")] { assert!(wav("shallow", &[], &note(pitch, &format!(" vib {cents}ct 5hz"))) != wav("steady", &[], &note(pitch, "")), "{cents}ct does move {pitch}, so it plays"); }
    let told = [("D2", "0.1"), ("C#2", "0.5")].map(|(pitch, cents)| (pitch, cents, check(&[], &note(pitch, &format!(" vib {cents}ct 5hz")))));
    let slipped: Vec<_> = told.iter().filter(|(_, _, t)| t["ok"] == true || remarks(t, "vibrato-too-shallow").len() != 1).map(|(pitch, cents, _)| (pitch, cents)).collect();
    assert!(slipped.is_empty(), "these round to the register they started on and still pass: {slipped:?}");
    for refused in told.iter().flat_map(|(_, _, t)| remarks(t, "vibrato-too-shallow")) {
        assert_eq!((&refused["lane"], &refused["at"], &refused["line"]), (&"voice1".into(), &"1.1".into(), &4.into()));
        assert!(refused["message"].as_str().is_some_and(|m| m.contains("vib")), "{refused}");
    }
}

#[test]
fn a_tail_says_whether_ten_seconds_capped_it() {
    let tail = |score: &str| check(&[], score)["stats"]["chip"]["tail"].clone();
    let (brief, endless) = (tail(&ENDLESS.replace("feedback 100", "feedback 0")), tail(ENDLESS));
    assert!(number(&brief["ms"]) < 10_000.0 && number(&endless["ms"]) == 10_000.0, "{brief} {endless}");
    assert_eq!((&brief["capped"], &endless["capped"]), (&Value::Bool(false), &Value::Bool(true)), "stats.chip.tail.capped is always there, and true when the measuring stopped before the ringing did");
}

#[test]
fn the_rms_of_a_hard_panned_song_is_measured_in_stereo() {
    let heard = frames(&wav("hard-left", &[], HARD_LEFT));
    let power = heard.iter().map(|[l, r]| (l * l + r * r) / 2.0).sum::<f64>() / heard.len() as f64;
    let stereo = 10.0 * (power / f64::from(i16::MAX).powi(2)).log10();
    let stats = &check(&[], HARD_LEFT)["stats"];
    for (whose, rms) in [("song", &stats["rms_dbfs"]), ("section", &stats["sections"][0]["rms_dbfs"]), ("bar", &stats["sections"][0]["bars"][0]["rms_dbfs"])] {
        assert!((number(rms) - stereo).abs() < 0.05, "the {whose} reports {rms} dbfs and the wav holds {stereo:.2}");
    }
}

#[test]
fn an_echo_on_the_nes_is_refused_at_its_line() {
    for (above, line) in [("", 1), ("; a comment\n\n", 3)] {
        let told = check(&[], &format!("{above}song \"s\" tempo 120 profile nes echo 16ms\npattern p bars 1 grid 4\nlane pulse1\n  1: C4 x1\n"));
        let refused = remarks(&told, "no-echo");
        assert_eq!(refused.len(), 1, "{told}");
        assert_eq!(refused[0]["line"], line, "{}", refused[0]);
    }
}

#[test]
fn an_overfull_sound_ram_never_needs_just_what_the_chip_has() {
    let told = check(&[], SEVEN_OVER);
    let [refused] = remarks(&told, "aram-overflow")[..] else { panic!("65,543 bytes don't fit: {told}") };
    let message = refused["message"].as_str().expect("a remark has a message").replace(',', "");
    let printed: Vec<f64> = message.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    assert!(message.contains("65543") || matches!(printed[..], [needs, has, ..] if needs > has), "{message}");
}

#[test]
fn a_bar_starts_on_the_sample_its_first_note_does() {
    // an even split of the section rounded up lands right at 121 and still misses at 66
    for (tempo, profile, lane) in [(121, "nes", "pulse1"), (121, "snes", "voice1 inst organ"), (66, "nes", "pulse1"), (66, "snes", "voice1 inst organ")] {
        let notes: String = (1..=8).map(|bar| format!("  {bar}.1: C4 x4\n")).collect();
        let told = check(&["--events"], &format!("song \"s\" tempo {tempo} profile {profile}\npattern p bars 8 grid 4\nlane {lane}\n{notes}"));
        let starts = |list: &Value| list.as_array().expect("a list").iter().map(|e| number(&e["start_seconds"])).collect::<Vec<_>>();
        assert_eq!(starts(&told["stats"]["sections"][0]["bars"]), starts(&told["events"]), "{profile} at {tempo}: bars, then the notes on their downbeats");
    }
}

#[test]
fn a_song_that_is_only_a_header_still_reports_its_chip() {
    let told = check(&[], "song \"s\" tempo 120 profile snes\n");
    assert_eq!(told["ok"], true, "{told}");
    assert_eq!(told["stats"]["chip"]["sound_ram"]["bytes"], 8192, "the driver is loaded even with nothing to play: {}", told["stats"]);
}

#[cfg(target_os = "linux")]
mod fenced {
    use super::*;

    fn fenced(fence: &[&str], args: &[&str], score: &str) -> Output {
        let mut command = Command::new("systemd-run");
        command.args(["--user", "--scope", "--quiet", "-p", "MemorySwapMax=0"]).args(fence.iter().flat_map(|p| ["-p", p])).arg(env!("CARGO_BIN_EXE_piro")).arg("check").args(args).arg("-");
        fed(command, score.as_bytes())
    }

    fn survives(fence: &[&str], args: &[&str], score: &str, why: &str) {
        let out = fenced(fence, args, score);
        assert!(out.status.success(), "{why}: {args:?} under {fence:?} ended with {}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    }

    // two lanes on two clocks taking turns slot by slot: never a clash, and nothing to skip for having one lane or one clock
    fn shelf(notes: u32) -> String {
        let lanes: String = [(2, "C7"), (3, "C2")].iter().map(|(voice, pitch)| {
            let hits: String = (voice - 2..notes).step_by(2).map(|n| format!("  {}.{}: {pitch} x1\n", n / 255 + 1, n % 255 + 1)).collect();
            format!("lane voice{voice} inst noise\n{hits}")
        }).collect();
        format!("song \"s\" tempo 120 profile snes\n{SHELVED}pattern shelf bars {} grid 255\n{lanes}", notes.div_ceil(255))
    }

    // the two megabyte name is cloned into every clash and every event, which is what makes either list worth gigabytes
    fn fat(roots: [&str; 2]) -> String {
        let chord = (0..30).map(|n| (2 * n).to_string()).collect::<Vec<_>>().join(",");
        let lanes: String = (1..=8).map(|voice| {
            let notes: String = (0..24).map(|n| format!("  {}.{}: {} x1 arp {chord}\n", n / 4 + 1, n % 4 + 1, roots[voice % 2])).collect();
            format!("lane voice{voice} inst organ\n{notes}")
        }).collect();
        format!("song \"s\" tempo 120 profile snes\npattern {} bars 6 grid 4\n{lanes}", "n".repeat(2_000_000))
    }

    #[test]
    fn a_shelf_of_noise_is_audited_in_seconds_not_minutes() {
        let fence = ["MemoryMax=2G", "RuntimeMaxSec=20"];
        survives(&fence, &["--summary"], &shelf(1 << 10), "a short shelf is quick");
        survives(&fence, &["--summary"], &shelf(1 << 17), "128k noises across two unplayed lanes should take under 20 s");
    }

    #[test]
    fn a_summary_never_pays_for_the_harmony_it_leaves_out() {
        let fence = ["MemoryMax=512M", "RuntimeMaxSec=120"];
        survives(&fence, &["--summary"], &fat(["C2", "C2"]), "the same score with nothing to clash fits");
        survives(&fence, &["--summary"], &fat(["C2", "C#2"]), "--summary prints no harmony, so it should gather none");
    }

    #[test]
    fn the_human_count_of_events_never_builds_the_events() {
        let fence = ["MemoryMax=256M", "RuntimeMaxSec=120"];
        survives(&fence, &["--summary", "--human"], &fat(["C2", "C2"]), "without --events the score fits");
        survives(&fence, &["--summary", "--human", "--events"], &fat(["C2", "C2"]), "--human only counts the events, so it should build none");
        survives(&fence, &["--summary", "--human", "--events"], &fat(["C2", "C#2"]), "nor should it gather the harmony");
    }
}

// these two are green from the start: they hold the line the snes merge drew through merged-notes, silent on snes and loud on nes
#[test]
fn back_to_back_snes_notes_never_warn_of_a_merge() {
    for inst in ["organ", "organ legato on", "kit", "noise"] {
        let told = check(&[], &format!("song \"s\" tempo 120 profile snes\npattern p bars 1 grid 4\nlane voice1 inst {inst}\n  1: C4 x2\n  3: C4 x2\n"));
        assert!(told["ok"] == true && remarks(&told, "merged-notes").is_empty(), "{inst}: {told}");
    }
}

#[test]
fn back_to_back_nes_notes_still_warn_of_a_merge() {
    for profile in ["", " profile nes", " profile nes-free"] {
        let told = check(&[], &format!("song \"s\" tempo 120{profile}\npattern p bars 1 grid 4\nlane pulse1\n  1: C4 x2\n  3: C4 x2\n"));
        assert!(told["ok"] == true && remarks(&told, "merged-notes").len() == 1, "`{profile}` holds straight through: {told}");
    }
}
