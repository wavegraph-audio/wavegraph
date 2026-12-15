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

// Keep the step and effects guides with the other display assets. The text
// and its line table both fit in the last partially occupied asset sector.
macro_rules! guide_lines {
    ($($line:literal),+ $(,)?) => {
        crate::assets::flash_asset!(&'static str, &[$(
            match core::str::from_utf8(crate::assets::flash_asset!(u8, $line.as_bytes())) {
                Ok(line) => line,
                Err(_) => panic!("guide text must be UTF-8"),
            },
        )+])
    };
}

fn card(labels: &Labels) -> (&'static str, &'static [&'static str]) {
    if matches!(labels.preset_role, PresetRole::Audition(_)) {
        return (
            "ASSIGN INSTRUMENT",
            &[
                "PRESETS   Browse instruments",
                "Pause to hear the highlighted one",
                "Keys      Play the focused strip",
                "EDIT      Keep choice and exit",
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
            &[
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
                        &[
                            "ALGO      9PM / Nylon / HOOKY",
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
                        &[
                            "K1        Filter cutoff",
                            "K2        Filter envelope depth",
                            "K3        Oscillator shape",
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
                        &[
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
                &[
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
            &[
                "K1-4      Channel levels 1-4",
                "PRESETS   Focus a channel",
                "SEL       On/off or exit solo",
                "Hold SEL  Solo focused channel",
                "SELECT    Edit one strip",
                "Hold EDIT to assign an instrument",
                "EDIT      Clipboard or tape loop",
            ],
        ),
        View::Channel => (
            "CHANNEL STRIP",
            &[
                "K1        Level",
                "K2 / K3   Reverb / echo sends",
                "PRESETS   Focus a channel",
                "SEL       On/off or exit solo",
                "Hold SEL  Solo focused channel",
                "Hold EDIT to assign an instrument",
                "HOME      Back to four faders",
            ],
        ),
        View::Fx if labels.insert_slot.is_some() => (
            "CHANNEL FX / INSERT",
            &[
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
            &[
                "PRESETS   Choose channel",
                "SELECT    Choose insert slot",
                "K2 / K3   Reverb / echo sends",
                "FX        Open Beat FX",
                "GLO       Open master FX",
            ],
        ),
        View::MasterFx(None) => (
            "MASTER FX",
            guide_lines![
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
            guide_lines![
                "SELECT    Choose rack device",
                "K1-4      Edit device",
                "SEL       Bypass device",
                "EDIT      Open Beat FX",
                "HOME      Back to master rack",
            ],
        ),
        View::BeatFx(effect) => {
            let title = match effect {
                BeatEffect::Echo => "SHARED ECHO / WHITE KEYS: SEND STEPS",
                BeatEffect::Slicer => "SLICER / 16 WHITE KEYS: TOGGLE STEPS",
                BeatEffect::Filter => "PCF / PATTERN CONTROLLED FILTER",
                BeatEffect::Flanger => "FLANGER / SEL: APPLY OR BYPASS",
            };
            let lines: &'static [&'static str] = if effect == BeatEffect::Filter {
                guide_lines![
                    "16 white  Toggle trigger steps",
                    "Black 1-8 Recall rhythm and enable",
                    "Black 9/10  Low-pass / band-pass",
                    "K1 Beats  K2 Cutoff  K3 Res  K4 Env",
                    "ALGO: Decay       SEL: On/off",
                    "SELECT: Effect    PRESETS: Channel",
                    "FX: Channel FX    GLO: Master FX",
                ]
            } else {
                guide_lines![
                    "SELECT    Choose effect",
                    "PRESETS   Choose channel",
                    "K1        Shared beat division",
                    "K2-4      Edit shown parameters",
                    "SEL       Apply, bypass or gate Echo",
                    "FX        Open Channel FX",
                    "GLO  Master FX        HOME  Back",
                ]
            };
            (title, lines)
        }
        View::Clipboard => (
            "PCM CLIPBOARD",
            &[
                "PRESETS   Source channel",
                "K1 / K2   Length / root note",
                "K3        Sample or tape loop",
                "REC       Arm or finish capture",
                "EDIT      Return to mixer",
            ],
        ),
        View::VoiceMode if labels.focus == Part::Guitar => (
            "GUITAR / VOICE MODE",
            &[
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
            &[
                "SELECT    Poly, chord or unison",
                "ALGO / K1 Chord in chord mode",
                "SEL       Next mode",
                "PRESETS   Choose channel",
                "EDIT      Return to instrument",
            ],
        ),
        View::SampleEdit => (
            "SAMPLE EDIT",
            &[
                "ALGO      Choose sample",
                "K1        Playback mode",
                "K2 / K3   Region start / end",
                "K4        Keyboard tracking",
                "EDIT      Return to instrument",
            ],
        ),
        View::Envelope if labels.focus == Part::Bass => (
            "303 ENVELOPE",
            &[
                "SELECT    Choose panel control",
                "ALGO      Sound or selected value",
                "HOME      Clear selection",
                "K1-4      Cutoff, res, env, decay",
            ],
        ),
        View::Envelope if labels.focus == Part::Guitar => (
            "GUITAR BEND",
            &[
                "ALGO      Bend depth in semitones",
                "K1-4      Delay, rise, hold, return",
                "Edits take effect at the next pick",
                "Zero depth turns off timed bends",
            ],
        ),
        View::Envelope if labels.focus == Part::Hoover => (
            "HOOVER ENVELOPE",
            &[
                "SELECT / SEL  Next parameter bank",
                "K1-4          Edit shown parameters",
                "PRESETS       Choose channel",
                "ENV           Return to instrument",
            ],
        ),
        View::Envelope if matches!(labels.focus, Part::Mono | Part::Polysynth) => (
            "AMP AND FILTER ENVELOPES",
            &[
                "SELECT / SEL  Amp or filter",
                "ALGO on filter: left own, right amp",
                "K1-4      Edit the displayed ADSR",
                "K2 on scope   Filter envelope depth",
                "ENV       Return to instrument",
            ],
        ),
        View::Envelope => (
            "ENVELOPE",
            &[
                "K1-4      Edit displayed controls",
                "PRESETS   Choose channel",
                "ENV       Return to instrument",
            ],
        ),
        View::Lfo => (
            "LFO",
            &[
                "K1-4      Shape, rate, depth, target",
                "SELECT    Free or synced rate",
                "SEL       Enable / bypass",
                "PRESETS   Choose channel",
            ],
        ),
        View::Arp => (
            "ARPEGGIATOR",
            &[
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
                guide_lines![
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
                guide_lines![
                    "Black 1-6 Choose drum row",
                    "White 1-16 Toggle steps in row",
                    "SELECT    Left rows, right pads",
                    "K1 / K2   Cursor / bar",
                    "SEL + key Erase / restore source",
                    "SEL + EDIT Undo step since save",
                    "REC Live pads   SAVE Store bank",
                ],
            ),
            Some(SeqPage::Step) => (
                "STEP EDIT",
                guide_lines![
                    "K1 / K2   Step / bar",
                    "Keys      Write at cursor",
                    "SEL + key Erase edited pitch / rest",
                    "SEL + EDIT Undo step since save",
                    "SAVE      Store bank when stopped",
                    "EDIT      Back to pattern",
                ],
            ),
            Some(SeqPage::Tempo) => (
                "TEMPO",
                guide_lines![
                    "K3        Set BPM",
                    "SELECT    Left patterns, right JAM",
                    "HOME      Back to pattern",
                ],
            ),
            Some(SeqPage::Jam) => (
                "JAM / SCENES AND TAKE",
                guide_lines![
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
                guide_lines![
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
                guide_lines![
                    "Keys      Record into pattern",
                    "Hold      Sustain across steps",
                    "303       Overlap keys for slide",
                    "REC       End note recording",
                    "HOME      Back",
                ],
            ),
            Some(SeqPage::Pattern) | None => (
                "PATTERN BANK",
                guide_lines![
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
        if self.page == Some(Page::Help) {
            return Ok(());
        }
        self.badge = None;
        self.selector.select(None);
        let (title, lines) = card(labels);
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
            for (i, line) in lines.iter().enumerate() {
                band.label(
                    line,
                    Point::new(8, 60 + 23 * i as i32),
                    Alignment::Left,
                    RACK.ink,
                );
            }
            band.label(
                "RELEASE HOME TO RETURN",
                Point::new(8, 222),
                Alignment::Left,
                RACK.muted,
            );
            lcd.write_rect_buffered(0, y, SIZE, BAND as u16, band.pixels.as_flattened())
                .await?;
        }
        lcd.flush().await?;
        self.page = Some(Page::Help);
        Ok(())
    }
}
