//! Momentary, read-only guide to the controls on the current page.

use super::{BAND, Page, Screen, mixer::Band, style::RACK};
use crate::{
    firmware::Labels,
    fx::BeatEffect,
    instrument::Part,
    panel::{PresetRole, View},
    sequencer::SeqPage,
};
use fm1_graphics::embedded_graphics::{prelude::Point, text::Alignment};
use fm1_rticx::{
    bsp::display::{Display, Error, SIZE},
    time::Clock,
};

// A slice of strings costs two 32-bit words per line before the first
// letter. Keep each card in one byte slice and share the repeated control
// column, including its padding. Try longer captions before their prefixes.
const PREFIXES: &[&str] = &[
    "PRESETS   Choose channel",
    "Hold EDIT to assign an instrument",
    "EDIT      Return to instrument",
    "FX        Open Beat FX",
    "SELECT    Choose ",
    "SELECT    ",
    "PRESETS   ",
    "EDIT      ",
    "SEL       ",
    "HOME      ",
    "K1-4      ",
    "ALGO      ",
    "K1        ",
    "ENV       ",
    "K1 / K2   ",
    "K2 / K3   ",
    "FX        ",
    "K3        ",
    "K4        ",
    "REC       ",
    "SAVE      ",
    "GLO       ",
    "Keys      ",
];

// Separate lines with a byte outside ASCII. A control byte at the start
// of a line indexes PREFIXES. All other bytes are printable ASCII.
const BREAK: u8 = 0xff;

#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "Each card fits seven LCD lines and at most 32 prefix codes."
)]
const fn pack<const N: usize>(lines: &[&str]) -> ([u8; N], usize) {
    assert!(PREFIXES.len() <= 32);
    let mut out = [0; N];
    let mut len = 0;
    let mut row = 0;
    while row < lines.len() {
        if row != 0 {
            if N != 0 {
                out[len] = BREAK;
            }
            len += 1;
        }
        let line = lines[row].as_bytes();
        assert!(!line.is_empty() && line[0] >= b' ' && line.is_ascii());
        let mut start = 0;
        let mut code = 0;
        while code < PREFIXES.len() {
            let prefix = PREFIXES[code].as_bytes();
            let mut i = 0;
            while i < prefix.len() && i < line.len() && prefix[i] == line[i] {
                i += 1;
            }
            if i == prefix.len() {
                if N != 0 {
                    out[len] = code as u8;
                }
                len += 1;
                start = i;
                break;
            }
            code += 1;
        }
        while start < line.len() {
            if N != 0 {
                out[len] = line[start];
            }
            len += 1;
            start += 1;
        }
        row += 1;
    }
    (out, len)
}

macro_rules! rows {
    ($($line:literal),+ $(,)?) => {{
        const LINES: &[&str] = &[$($line),+];
        // Measure first, then emit exactly that many bytes. Only the
        // second pass's packed array is referenced in the firmware.
        const DATA: &[u8] = &pack::<{ pack::<0>(LINES).1 }>(LINES).0;
        DATA
    }};
}

fn card(labels: &Labels) -> (&'static str, &'static [u8]) {
    if let Some(scene) = labels.visual {
        use crate::visualizer::Scene;
        if labels.tuning.editing {
            return (
                "VISUAL EDIT",
                rows![
                    "K1        Twist / ribbon motion",
                    "K2        Trail length",
                    "K3        Size",
                    "K4        Color",
                    "EDIT      Back to sound knobs",
                    "PRESETS   Choose channel",
                    "HOME      Return to scope",
                ],
            );
        }
        return (
            match scene {
                Scene::Vortex => "VORTEX",
                Scene::Ribbon => "RIBBON",
                Scene::Orbit => "ORBIT",
            },
            rows![
                "HOME      Return to scope",
                "Hold FX   Vortex / Ribbon / Orbit",
                "HOME+SEL  Voice or post-MASTER mix",
                "PRESETS   Choose channel",
                "White 1-16  Choose pattern",
                "EDIT      K1-4 sound / visuals",
                "ALGO  Sound    Hold GLO to mix",
            ],
        );
    }
    if matches!(labels.preset_role, PresetRole::Audition(_)) {
        return (
            "ASSIGN INSTRUMENT",
            rows![
                "PRESETS   Browse instruments",
                "Pause to hear the highlighted one",
                "Keys      Play the focused strip",
                "Release EDIT to keep the choice",
            ],
        );
    }
    match labels.view {
        View::Scope if labels.focus == Part::Bass => (
            if labels.bass_control.is_some() {
                "ALGO      Edit selected control"
            } else {
                "ALGO      Recall a 303 sound"
            },
            rows![
                "PRESETS   Choose channel 1-4",
                "SELECT    Choose a 303 dial",
                "HOME      Clear dial / open JAM",
                "Hold EDIT to assign an instrument",
                "GLO       Mixer / hold to mix live",
                "Hold a key, tap another to slide",
                "FX        Open Beat FX",
            ],
        ),
        View::Scope => {
            let local = match labels.focus {
                Part::Guitar => {
                    return (
                        "GUITAR",
                        rows![
                            "ALGO      9PM / NYLON / HOOKY",
                            "EDIT      Slide / Poly",
                            "SELECT    Transpose",
                            "K1        Bend depth in semitones",
                            "K2-4      Delay, rise, return",
                            "ENV       Edit bend and hold",
                            "Wheel     +/-2 st or CC1 up 2 st",
                        ],
                    );
                }
                Part::Bass | Part::Hoover | Part::Fm => "ALGO      Recall a sound",
                Part::Mono | Part::Polysynth => {
                    return (
                        labels.focus.name(),
                        rows![
                            "K1 / K2   Cutoff / filter env depth",
                            "K3        Shape / PWM amount",
                            "K4        PWM rate on SQUARE",
                            "ALGO      Oscillator waveform",
                            "SELECT    Transpose",
                            "ENV       Envelopes / HOME  JAM",
                            "Hold EDIT to assign an instrument",
                        ],
                    );
                }
                Part::Wavetable if crate::wavetable::is_organ(labels.voice.waveform) => {
                    return (
                        "WAVETABLE / HOUSE STABS",
                        rows![
                            "In CHORD, one key plays a chord",
                            "Tap D between the kick drums",
                            "Try G or A to move the stab",
                            "K1        Key percussion",
                            "EDIT      Voice mode / chord",
                            "SELECT    Transpose on scope",
                            "ALGO      Wavetable bank",
                        ],
                    );
                }
                Part::Wavetable => "ALGO      Wavetable bank",
                Part::Sampler => "ALGO      Sample or clipboard",
                Part::Supersaw => "K3 / K4   Detune / saw mix",
                Part::Tr808 | Part::Tr909 => "Keys      Play drum voices",
            };
            (
                local,
                rows![
                    "PRESETS   Choose channel 1-4",
                    "Hold EDIT to assign an instrument",
                    "HOME      JAM    GLO  Mixer",
                    "Hold GLO  Mix while you play",
                    "FX / ENV  Beat FX / envelope",
                    "ARP / LFO Arpeggiator / modulation",
                ],
            )
        }
        View::Mixer => (
            "MIXER / LEVELS",
            rows![
                "K1-4      Channel levels 1-4",
                "PRESETS   Focus a channel",
                "SEL       Mute strip or exit solo",
                "Hold SEL  Solo focused channel",
                "SELECT    Edit one strip",
                "Hold EDIT to assign an instrument",
                "EDIT      Clipboard or tape loop",
            ],
        ),
        View::Channel => (
            "CHANNEL STRIP",
            rows![
                "K1        Level",
                "K2 / K3   Reverb / echo sends",
                "PRESETS   Focus a channel",
                "SEL       Mute strip or exit solo",
                "Hold SEL  Solo focused channel",
                "Hold EDIT to assign an instrument",
                "HOME      Back to four faders",
            ],
        ),
        View::Fx if labels.insert_slot.is_some() => (
            "CHANNEL FX / INSERT",
            rows![
                "SELECT    Choose insert slot",
                "PRESETS   Choose channel",
                "ALGO      Assign effect to slot",
                "K1-4      Effect parameters",
                "SEL       Bypass selected insert",
                "FX        Open Beat FX",
                "HOME      Return to sends",
            ],
        ),
        View::Fx => (
            "CHANNEL FX",
            rows![
                "PRESETS   Choose channel",
                "SELECT    Choose insert slot",
                "K2 / K3   Reverb / echo sends",
                "FX        Open Beat FX",
                "GLO       Open master FX",
            ],
        ),
        View::MasterFx(None) => (
            "MASTER FX",
            rows![
                "SELECT    Choose rack device",
                "ALGO left   Half output (-6 dB)",
                "ALGO right  Full output (0 dB)",
                "EDIT      Open Beat FX",
                "FX        Return to mixer",
                "GLO       Return to FX bank",
            ],
        ),
        View::MasterFx(Some(_)) => (
            "MASTER FX DEVICE",
            rows![
                "SELECT    Choose rack device",
                "K1-4      Edit device",
                "SEL       Bypass device",
                "EDIT      Open Beat FX",
                "HOME      Back to master rack",
            ],
        ),
        View::BeatFx(effect) => {
            let title = match effect {
                BeatEffect::Echo => super::beat_fx::ECHO_GUIDE,
                BeatEffect::Slicer => "SLICER / 16 WHITE KEYS: TOGGLE STEPS",
                BeatEffect::Filter => "PCF / PATTERN CONTROLLED FILTER",
                BeatEffect::Flanger => "FLANGER / SEL: APPLY OR BYPASS",
            };
            let lines = if effect == BeatEffect::Filter {
                rows![
                    "16 white  Toggle trigger steps",
                    "Black 1-8 Recall rhythm and enable",
                    "Black 9/10  Low-pass / band-pass",
                    "K1 Beats  K2 Cutoff  K3 Res  K4 Env",
                    "ALGO: Decay       SEL: On/off",
                    "SELECT: Effect    PRESETS: Channel",
                    "FX: Channel FX    GLO: Master FX",
                ]
            } else {
                rows![
                    "SELECT    Choose effect",
                    "PRESETS   Choose channel",
                    "K1        Shared beat division",
                    "K2-4      Edit shown parameters",
                    "SEL       Apply, bypass or gate send",
                    "FX        Open Channel FX",
                    "GLO  Master FX        HOME  Back",
                ]
            };
            (title, lines)
        }
        View::Clipboard => (
            "PCM CLIPBOARD",
            rows![
                "PRESETS   Source channel",
                "K1 / K2   Length / root note",
                "K3        Sample or tape loop",
                "REC       Arm or finish capture",
                "EDIT      Return to mixer",
            ],
        ),
        View::VoiceMode if labels.focus == Part::Guitar => (
            "GUITAR / VOICE MODE",
            rows![
                "SELECT    Slide / Poly",
                "SEL       Switch mode",
                "SLIDE     Overlap keys to glide",
                "Lift the new key to glide back",
                "POLY      Play up to four notes",
                "PRESETS   Choose channel",
                "EDIT      Return to instrument",
            ],
        ),
        View::VoiceMode => (
            "VOICE MODE",
            rows![
                "SELECT    Poly, chord or unison",
                "ALGO / K1 Chord or unison spread",
                "K2        Invert chord",
                "K3        Browse memories M1-M8",
                "K4 right  Learn 2-4 held notes",
                "K4 left   Recall on this channel",
                "EDIT      Return to instrument",
            ],
        ),
        View::SampleEdit => (
            "SAMPLE EDIT",
            rows![
                "ALGO      Choose sample",
                "K1        Playback mode",
                "K2 / K3   Region start / end",
                "K4        Keyboard tracking",
                "EDIT      Return to instrument",
            ],
        ),
        View::Envelope if labels.focus == Part::Bass => (
            "303 ENVELOPE",
            rows![
                "SELECT    Choose panel control",
                "ALGO      Sound or selected value",
                "HOME      Clear selection",
                "K1-4      Cutoff, res, env, decay",
            ],
        ),
        View::Envelope if labels.focus == Part::Guitar => (
            "GUITAR BEND",
            rows![
                "ALGO      Bend depth in semitones",
                "K1-4      Delay, rise, hold, return",
                "Edits take effect at the next pick",
                "Zero depth turns off timed bends",
            ],
        ),
        View::Envelope if labels.focus == Part::Hoover => (
            "HOOVER ENVELOPE",
            rows![
                "SELECT / SEL  Next parameter bank",
                "K1-4          Edit shown parameters",
                "PRESETS       Choose channel",
                "ENV           Return to instrument",
            ],
        ),
        View::Envelope if matches!(labels.focus, Part::Mono | Part::Polysynth) => (
            "AMP AND FILTER ENVELOPES",
            rows![
                "SELECT / SEL  Amp or filter",
                "ALGO on filter: left own, right amp",
                "K1-4      Edit the displayed ADSR",
                "K2 on scope   Filter envelope depth",
                "ENV       Return to instrument",
            ],
        ),
        View::Envelope => (
            "ENVELOPE",
            rows![
                "K1-4      Edit displayed controls",
                "PRESETS   Choose channel",
                "ENV       Return to instrument",
            ],
        ),
        View::Lfo => (
            "LFO",
            rows![
                "K1-4      Shape, rate, depth, target",
                "SELECT    Free or synced rate",
                "SEL       Enable / bypass",
                "PRESETS   Choose channel",
            ],
        ),
        View::Arp => (
            "ARPEGGIATOR",
            rows![
                "K1 / K2   Order / rate",
                "K3 / K4   Octaves / gate",
                "SELECT    Latch on / off",
                "SEL       Enable / bypass",
                "PRESETS   Choose channel",
            ],
        ),
        View::Sequencer => match labels.seq.page {
            Some(SeqPage::Generate) => (
                "PATTERN GENERATOR",
                rows![
                    "K1        Generation mode",
                    "K2 / Keys Root     K3 Scale",
                    "K4        Density",
                    "SEL       Roll and audition",
                    "PLAY      Start or stop",
                    "EDIT      Keep this pattern",
                    "HOME      Cancel",
                ],
            ),
            Some(SeqPage::Step) if labels.focus.is_kit() => (
                "DRUM STEP EDIT",
                rows![
                    "SELECT or black 1-6   Drum",
                    "White 1-16  Tap hit, hold + K3 vel",
                    "K3 Rotate   SEL + SELECT left Undo",
                    "K1 Cursor   K2 Bar   K4 STEP/PADS",
                    "SEL + key Erase / restore source",
                    "SEL + EDIT Undo step since save",
                    "REC Live pads   SAVE Store bank",
                ],
            ),
            Some(SeqPage::Step) if labels.focus == Part::Bass && labels.seq.entry.active() => (
                "303 PHRASE",
                rows![
                    "Keys      Write riff at new root",
                    "K1 / K2   Step / bar",
                    "K3        Rotate the next copy",
                    "SELECT    Left for single steps",
                    "SEL + SELECT left  Undo phrase bar",
                    "SEL + key Rest at cursor",
                    "SEL + EDIT Undo step since save",
                ],
            ),
            Some(SeqPage::Step) if labels.focus == Part::Bass => (
                "303 STEP EDIT",
                rows![
                    "K1 / K2   Step / bar",
                    "K3        Advance per key (0 stays)",
                    "K4        Phrase length in steps",
                    "SELECT    Right to copy from cursor",
                    "SEL + SELECT left  Undo phrase bar",
                    "Keys      Write   SEL + key Rest",
                    "SEL + EDIT Undo step since save",
                ],
            ),
            Some(SeqPage::Step) => (
                "STEP EDIT",
                rows![
                    "K1 / K2   Step / bar",
                    "K3        Advance per key (0 stays)",
                    "Keys      Write at cursor",
                    "SEL + key Erase edited pitch / rest",
                    "SEL + EDIT Undo step since save",
                    "SAVE      Store bank when stopped",
                    "EDIT      Back to pattern",
                ],
            ),
            Some(SeqPage::Tempo) => (
                "TEMPO",
                rows![
                    "K3        Set BPM",
                    "SELECT    Left patterns, right JAM",
                    "HOME      Back to pattern",
                ],
            ),
            Some(SeqPage::Jam) => (
                "JAM / SCENES AND TAKE",
                rows![
                    "F3 G3 A3 B3  Launch, incl. +SAVE",
                    "SAVE+C4 D4 E4 F4  Store A-D",
                    "Other keys   Play focused channel",
                    "REC          Record or finish take",
                    "K4           Left FREE, right LOCK",
                    "SAVE         Save bank when stopped",
                    "SELECT right Edit take / HOME back",
                ],
            ),
            Some(SeqPage::Take) => (
                "TAKE / LAUNCH EDITOR",
                rows![
                    "Stop transport to edit a take",
                    "K1           Select bar",
                    "K2           Move launch to empty bar",
                    "K3           Set scene A-D",
                    "K4           Set length in bars",
                    "SEL          Clear launch",
                    "HOME         Back to JAM",
                ],
            ),
            Some(SeqPage::Record) => (
                "NOTE RECORDING",
                rows![
                    "Keys      Record into pattern",
                    "Hold      Sustain across steps",
                    "303       Overlap keys for slide",
                    "REC       End note recording",
                    "HOME      Back",
                ],
            ),
            Some(SeqPage::Pattern) | None => (
                "PATTERN BANK",
                rows![
                    "PRESETS   Choose channel",
                    "White 1-16 Pattern   SEL Mute",
                    "Black 1 New bar   2 Duplicate bar",
                    "Black 3 Back / Undo when stopped",
                    "EDIT      Steps / hold to generate",
                    "SAVE      Store bank when stopped",
                    "REC       Notes   SELECT Tempo",
                ],
            ),
        },
    }
}

impl Screen {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "At most seven guide lines fit within the panel"
    )]
    pub(crate) async fn help(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        labels: &Labels,
    ) -> Result<(), Error> {
        self.machine.reset();
        if self.page == Some(Page::Help) {
            return Ok(());
        }
        self.badge = None;
        self.selector.select(None);
        let (title, lines) = card(labels);
        let scope = labels.view == View::Scope
            && labels.visual.is_none()
            && !matches!(labels.preset_role, PresetRole::Audition(_));
        let footer = if scope {
            "SEL Pattern on/off  HOME+SEL Voice/DAC"
        } else {
            "RELEASE HOME TO RETURN"
        };
        let mut lcd = lcd.as_async(clock)?;
        for y in (0..SIZE).step_by(BAND) {
            let mut band = Band::new(self.strip, 0, y, SIZE, BAND as u16, RACK.face);
            band.title("PANEL GUIDE", Point::new(8, 5), RACK.ink);
            band.label(
                labels.channel.label(),
                Point::new(208, 7),
                Alignment::Right,
                RACK.muted,
            );
            band.label(title, Point::new(8, 33), Alignment::Left, RACK.accent);
            for (i, mut line) in lines.split(|&b| b == BREAK).enumerate() {
                let mut point = Point::new(8, 60 + 23 * i as i32);
                if let Some(prefix) = PREFIXES.get(usize::from(line[0])) {
                    band.label(prefix, point, Alignment::Left, RACK.ink);
                    // The guide always uses the fixed six-pixel face.
                    point.x += 6 * prefix.len() as i32;
                    line = &line[1..];
                }
                let text = core::str::from_utf8(line).expect("ASCII guide");
                band.label(text, point, Alignment::Left, RACK.ink);
            }
            if scope {
                band.label(
                    "FX  Tap for Beat FX / Hold for visuals",
                    Point::new(8, 210),
                    Alignment::Left,
                    RACK.muted,
                );
            }
            band.label(footer, Point::new(8, 222), Alignment::Left, RACK.muted);
            lcd.write_rect_buffered(0, y, SIZE, BAND as u16, band.pixels.as_flattened())
                .await?;
        }
        lcd.flush().await?;
        self.page = Some(Page::Help);
        Ok(())
    }
}
