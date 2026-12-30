//! Fixed-size panels share one pair of clocks and one set of meter readings.
//! In FX, the first pair of knobs edits the strip's two inserts. The
//! second pair edits the selected deck or master. GLO replaces those
//! controls with the final limiter. Both editors keep the stereo meters.
use super::*;
use crate::controls::MAX_DRIVE_DB;
#[cfg(feature = "browser")]
use crate::radio::LinkState;

// Leave three clear pixels on each side of the focus triangle. The
// 30 six-pixel USB title cells start at x=18 and end before the divider.
const TITLE_EDGE: u16 = 198;
pub(super) const EQ_HEIGHT: u16 = 18;

fn text(args: core::fmt::Arguments<'_>) -> heapless::String<40> {
    let mut out = heapless::String::new();
    out.write_fmt(args).expect("at most forty display cells");
    out
}

#[cfg(feature = "browser")]
fn source_line(mut line: heapless::String<40>, status: &Status) -> (heapless::String<40>, Ink) {
    // The last USB fault stays latched after recovery. Keep the current
    // decoder and waveform tags visible beside it whenever they fit.
    let color = if status.usb_fault[0] != 0 {
        let fault = core::str::from_utf8(&status.usb_fault).unwrap_or("USB ERROR");
        line.clear();
        if fault.starts_with("USB ") {
            line.push_str("LAST ").expect("five cells");
        }
        line.push_str(fault.trim_end()).expect("at most 32 cells");
        APRICOT
    } else {
        WHITE
    };
    for (deck, [codec, detail]) in ['A', 'B'].into_iter().zip(status.sources) {
        if codec != 0 && line.capacity().saturating_sub(line.len()) >= 5 {
            let _ = write!(line, " {deck}:{}{}", char::from(codec), char::from(detail));
        }
    }
    (line, color)
}

#[cfg(all(feature = "browser", any(target_os = "none", test)))]
fn meter_lines([a, b]: [u16; 2], r: crate::browser::meter::Report) -> [heapless::String<40>; 2] {
    let width = if r.singles_only {
        1
    } else {
        crate::browser::READ_SECTORS
    };
    [
        text(format_args!(
            "L{a}+{b} T{} S{} C{} U{}",
            r.elapsed, r.sectors, r.calls, r.singles
        )),
        text(format_args!(
            "D{} Q{} H{} X{} {width} W{}",
            r.wall, r.pairs, r.hits, r.max_gap_us, r.assist
        )),
    ]
}

#[cfg(all(feature = "browser", test))]
#[test]
fn meter_fits_even_when_every_field_saturates() {
    let v = u16::MAX;
    let r = crate::browser::meter::Report {
        elapsed: v,
        sectors: v,
        calls: v,
        singles: v,
        wall: v,
        assist: v,
        pairs: v,
        hits: v,
        max_gap_us: v,
        ..Default::default()
    };
    let [a, b] = meter_lines([v; 2], r);
    assert_eq!(a, "L65535+65535 T65535 S65535 C65535 U65535");
    assert_eq!(b, "D65535 Q65535 H65535 X65535 8 W65535");
    let mut fallback = r;
    fallback.singles_only = true;
    let [_, b] = meter_lines([v; 2], fallback);
    assert_eq!(b, "D65535 Q65535 H65535 X65535 1 W65535");
}

fn beat_name(beat: Beat) -> &'static str {
    match beat {
        Beat::Echo => "ECHO",
        Beat::Flanger => "FLANGER",
        Beat::Slicer => "SLICER",
        Beat::Spiral => "SPIRAL",
    }
}

fn channel_name(channel: Channel) -> &'static str {
    match channel {
        Channel::Filter => "FILTER",
        Channel::Reverb => "REVERB",
    }
}

pub(super) fn motion(d: Settings) -> &'static str {
    // Match the transport's precedence. A panel scrub moves even a held
    // platter. Opposing panel and rim nudges can cancel while playing.
    let bend = 40 * i16::from(d.nudge);
    #[cfg(feature = "browser")]
    let bend = bend + i16::from(d.bend);
    match (d.scrub, bend.signum(), d.playing) {
        (-1, _, _) => "REV",
        (1, _, _) => "FWD",
        #[cfg(feature = "browser")]
        (_, _, _) if d.hold => "HOLD",
        (_, -1, true) => "DRAG",
        (_, 1, true) => "PUSH",
        (_, _, true) => "PLAY",
        _ => "STOP",
    }
}

/// Leave the full title width to the track names. An active insert
/// appears under its own meter. Show a master effect under both meters
/// with an M prefix to distinguish it from two active deck effects.
fn indicators(ctl: &Controls) -> [(&'static str, &'static str); 2] {
    [0, 1].map(|i| {
        let d = ctl.decks[i];
        // A pad can leave the other insert wet while it controls this
        // one. Keep both audible effects visible after closing FX.
        let ch = match (
            d.insert_amount(Channel::Filter),
            d.insert_amount(Channel::Reverb) != 0,
        ) {
            (0, false) => "",
            (0, true) => "RV",
            (a, true) if a < 0 => "L+R",
            (_, true) => "H+R",
            (a, _) if a < 0 => "LP",
            _ => "HP",
        };
        let unit = ctl.fx.unit(Route::DECKS[i]);
        let beat = if ctl.fx.master() {
            match ctl.fx.unit(Route::Master).beat {
                Beat::Echo => "M ECHO",
                Beat::Flanger => "M FLANGER",
                Beat::Slicer => "M SLICER",
                Beat::Spiral => "M SPIRAL",
            }
        } else if unit.enabled {
            beat_name(unit.beat)
        } else {
            ""
        };
        (ch, beat)
    })
}

/// Left edges of both FILTER targets and the one whose value is on screen.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct FxTargets {
    left: [Option<u16>; 2],
    highlight: Option<(u16, Ink)>,
}

#[cfg(feature = "browser")]
fn fx_targets(ctl: &Controls) -> FxTargets {
    use crate::controls::FxKnob;

    let knobs = ctl.fx_knobs();
    let left = [0, 1].map(|i| {
        knobs[i].map(|target| match target {
            FxKnob::Insert => match ctl.decks[i].channel {
                Channel::Filter => 0,
                Channel::Reverb => 56,
            },
            FxKnob::Depth => 112,
            FxKnob::Interval => 176,
        })
    });
    // Master shares the focused deck's inserts but owns its beat controls.
    let i = ctl.insert_deck();
    let highlight = match (ctl.editor, knobs[i]) {
        (Route::Master, Some(FxKnob::Depth | FxKnob::Interval)) => None,
        _ => left[i].map(|x| (x, DECK[i])),
    };
    FxTargets { left, highlight }
}

#[cfg(not(feature = "browser"))]
fn fx_targets(_: &Controls) -> FxTargets {
    FxTargets::default()
}

fn meter_top(ctl: &Controls) -> u16 {
    if indicators(ctl) == [("", ""); 2] {
        8
    } else {
        4
    }
}

/// Show amber for one second after a dropout. Two affected blocks less
/// than a second apart turn it red, even if the LCD missed the first.
pub(super) fn lights(status: &Status) -> [Option<Ink>; 2] {
    const SECOND: u32 = fm1::time::Timers::TICK_HZ;
    let [previous, last] = status.misses;
    let audio = if !status.has_dropout() || status.ticks.wrapping_sub(last) >= SECOND {
        None
    } else if last.wrapping_sub(previous) < SECOND {
        Some(RED)
    } else {
        Some(AMBER)
    };
    #[cfg(feature = "browser")]
    let radio = match status.link {
        LinkState::Ready(_) => Some(GREEN),
        LinkState::Scanning
        | LinkState::Connecting
        | LinkState::Discovering
        | LinkState::Passkey(_)
            if status.ticks % SECOND < SECOND / 2 =>
        {
            Some(BLUE)
        }
        _ => None,
    };
    #[cfg(not(feature = "browser"))]
    let radio = None;
    [radio, audio]
}

impl<P: Stored> Canvas<'_, P> {
    // The USB radio starts at x=219, leaving room after the title divider.
    // The demo has a narrower gap after WG. Keep both lamp cells fixed.
    fn battery(&mut self, usb: bool, low: bool) -> Area {
        let cell = Area::new(if usb { 204 } else { 132 }, 5, 11, 6);
        self.rect(cell.x, cell.y, cell.w, cell.h, BLACK);
        if low {
            for (dx, dy, w, h) in [
                (0, 0, 9, 1),
                (0, 5, 9, 1),
                (0, 1, 1, 4),
                (8, 1, 1, 4),
                (9, 2, 2, 2),
                (2, 2, 2, 2),
            ] {
                self.rect(cell.x + dx, cell.y + dy, w, h, RED);
            }
        }
        cell
    }

    /// Same seven-pixel disc and spacing for both indicators. Keep the
    /// right cell reserved so an audio warning never moves the radio light.
    pub(super) fn lights(&mut self, usb: bool, bg: Ink, status: &Status) -> Area {
        let left = if usb { 219 } else { 145 };
        let cell = Area::new(left, 5, 18, 7);
        self.rect(cell.x, cell.y, cell.w, cell.h, bg);
        for (x, color) in [left, left + 11].into_iter().zip(lights(status)) {
            if let Some(ink) = color {
                for (row, inset) in (0_u16..).zip([2, 1, 0, 0, 0, 1, 2]) {
                    self.rect(x + inset, cell.y + row, 7 - 2 * inset, 1, ink);
                }
            }
        }
        cell
    }
}

/// Reserve the detailed radio state and recovery instructions for HOME.
#[cfg(feature = "browser")]
pub(super) fn link_label(link: LinkState) -> (heapless::String<40>, Ink) {
    let warning = PEAK;
    let (label, color) = match link {
        LinkState::Off => ("BLE OFF", MUTED),
        LinkState::Scanning => ("BLE SCAN", APRICOT),
        LinkState::Connecting => ("BLE CONNECTING", APRICOT),
        LinkState::Discovering => ("BLE DISCOVERING MIDI", APRICOT),
        LinkState::Ready(true) => ("BLE MIDI ENCRYPTED", MINT),
        LinkState::Ready(false) => ("BLE MIDI UNENCRYPTED", APRICOT),
        LinkState::PairFailed(code) => {
            return (
                text(format_args!("BLE PAIR FAILED {code:02X}  ARP TO RETRY")),
                warning,
            );
        }
        LinkState::Passkey(key @ 0..=999_999) => {
            return (text(format_args!("KEY {key:06}")), WHITE);
        }
        LinkState::Reset => ("BLE STOP FAILED  RESTART FM-1", warning),
        LinkState::Failed(error) => {
            use fm1_bluetooth::StartError;
            let stage = match error {
                StartError::SupplySetup(_) => "P33",
                StartError::Cpu1Active => "CPU1 ACTIVE",
                StartError::InterruptInUse => "IRQ IN USE",
                StartError::Calibration => "CALIBRATION",
                StartError::Address => "ADDRESS",
                StartError::Unavailable => "UNAVAILABLE",
                _ => "START",
            };
            return (text(format_args!("BLE {stage}  RESTART FM-1")), warning);
        }
        LinkState::Passkey(_) => ("BLE FAULT", warning),
    };
    (text(format_args!("{label}")), color)
}

#[cfg(feature = "browser")]
impl<P: Stored> Canvas<'_, P> {
    pub(super) fn crossfader(&mut self, y: u16, crossfader: u8, usb: bool) -> Area {
        let (left, width, travel) = if usb {
            (TITLE_EDGE + 1, 40, 20)
        } else {
            (107, 60, 36)
        };
        let cell = Area::new(left, y + 3, width, 12);
        self.rect(cell.x, cell.y, cell.w, cell.h, BLACK);

        // Round 0..127 onto an even travel so values 63 and 64
        // both land on the center tick, including on the short rail.
        let center = left + width / 2;
        let start = center - travel / 2;
        let x = start + (u16::from(crossfader.min(127)) * travel + 63) / 127;
        self.small(left + 4, y + 4, "A", MINT);
        self.small(left + width - 4, y + 4, "B", APRICOT);
        self.rect(start, y + 8, travel + 1, 2, EDGE);
        self.rect(center, y + 5, 1, 8, MUTED);
        self.rect(x - 2, y + 4, 5, 10, WHITE);
        self.rect(x, y + 5, 1, 8, INK);
        cell
    }

    pub(super) fn diagnostics(&mut self, h: u16, status: Status) {
        use wavegraph_ui::embedded_graphics::mono_font::ascii::{FONT_5X7, FONT_5X8};
        let trial = status.trial_ms;
        // Five rows need 54 pixels with the overview, or 35 without.
        // Keep the full BLE and USB fault rows below the LOAD estimate.
        let (font, top, step) = match (h > 38, trial.is_some()) {
            (true, true) => (&FONT_6X10, 1, 11),
            (false, true) => (&FONT_5X7, 1, 7),
            (true, false) => (&FONT_6X10, 3, 13),
            (false, false) => (&FONT_5X8, 1, 9),
        };
        self.rect(0, 0, 240, h, BACK);
        let fps = {
            // The rail shows what was requested. HOME shows which decks
            // actually contributed vocoder output in the last DAC refill.
            let label = match status.locked {
                [true, true] => "KLAB",
                [true, false] => "KLA-",
                [false, true] => "KL-B",
                [false, false] => "KL--",
            };
            // Keep both cumulative counters even in a very long set.
            let mut line = text(format_args!(
                "{label} {}F XR{} BUF{}",
                status.fps, status.xruns, status.starvation
            ));
            let supply = text(format_args!(
                " IN {}+{}",
                status.supply_ms[0][0], status.supply_ms[1][0]
            ));
            let _ = line.push_str(&supply);
            line
        };
        let peak = {
            let mut line = text(format_args!(
                "CPU1 {}us A{} B{}ms",
                status.render_us, status.buffer_ms[0], status.buffer_ms[1]
            ));
            let run = text(format_args!(
                " RUN {}+{}",
                status.supply_ms[0][1], status.supply_ms[1][1]
            ));
            let _ = line.push_str(&run);
            line
        };
        let (link, color) = link_label(status.link);
        // A click and both LOAD presses fit together, newest on the left.
        // Leave pairing errors and reconnect instructions visible.
        let aes = if status.link != LinkState::Ready(true) {
            "OPEN"
        } else if status.packet_aes == crate::radio::PacketAes::Hardware {
            "HW"
        } else {
            "ENC"
        };
        let link = if matches!(status.link, LinkState::Ready(_)) {
            let mut line = text(format_args!("BLE {aes} MIDI"));
            for [status, key, value] in status.midi {
                if status != 0 {
                    let _ = write!(line, " {status:02X}{key:02X}{value:02X}");
                }
            }
            line
        } else {
            link
        };
        // While playing locked, report the stages of one actual peak
        // block. Summing separate stage maxima could exceed any real job.
        let (link, color) = if status.locked != [false; 2]
            && status.lock_us != [0; 4]
            && matches!(status.link, LinkState::Ready(_) | LinkState::Off)
        {
            let [f, p, i, o] = status.lock_us;
            let mut timings = text(format_args!("F{f} P{p} I{i} O{o} us"));
            if status.link != LinkState::Off {
                let _ = write!(timings, " BLE {aes}");
            }
            (timings, MINT)
        } else {
            (link, color)
        };
        let (link, color) = if status.packet_aes == crate::radio::PacketAes::Fault {
            (text(format_args!("BLE AES FAULT / RESTART FM-1")), PEAK)
        } else {
            (link, color)
        };
        // Three full u32 counters plus ten fixed cells fit the wider font.
        let midi = text(format_args!(
            "RX{} TX{} GAPS{}",
            status.rx, status.tx, status.gaps
        ));
        self.label(
            120,
            top,
            font,
            &fps,
            if status.has_dropout() { PEAK } else { MINT },
        );
        self.label(120, top + step, font, &peak, WHITE);
        let mut y = top + 2 * step;
        #[cfg(target_os = "none")]
        let meter = if status.packet_aes != crate::radio::PacketAes::Fault
            && matches!(status.link, LinkState::Ready(_) | LinkState::Off)
        {
            trial
                .zip(crate::browser::usb::usb_sample())
                .map(|(load, report)| meter_lines(load, report))
        } else {
            None
        };
        #[cfg(not(target_os = "none"))]
        let meter: Option<[heapless::String<40>; 2]> = None;
        if let Some([load, timing]) = meter {
            self.label(120, y, font, &load, APRICOT);
            y += step;
            self.label(120, y, font, &timing, WHITE);
        } else {
            if let Some([a, b]) = trial {
                let line = text(format_args!("LAST LOAD {a}+{b} ms/s"));
                self.label(120, y, font, &line, APRICOT);
                y += step;
            }
            self.label(120, y, font, &link, color);
        }
        y += step;
        if status.key_fault {
            self.label(120, y, font, "KEY LOCK OFF / FFT FAULT", APRICOT);
            return;
        }
        let (midi, color) = source_line(midi, &status);
        self.label(120, y, font, &midi, color);
    }
}

/// Compute tenths of a second from the same row as the waveform. Elapsed
/// counts through the 60-second recording. Remaining is the listening time
/// at the selected speed. Round both once, after the pitch adjustment.
pub(super) fn clocks(row: u16, pitch: i16) -> [u32; 2] {
    let bins = u32::from(row);
    let rate = u32::try_from(1000 + i32::from(pitch)).expect("positive tempo");
    let den = 4096 * rate;
    [
        (bins * 600 + 2048) / 4096,
        ((4096 - bins) * 600_000 + den / 2) / den,
    ]
}

impl<P: Stored> Canvas<'_, P> {
    /// The library and the mixer share the same live headers. A blink
    /// only transfers the lamp cells, even on a long stationary title.
    pub(super) fn header(
        &mut self,
        i: usize,
        y: u16,
        usb: Option<&str>,
        (controls, status): (&Controls, &Status),
        previous: Option<(&Controls, &Status)>,
    ) -> Option<Area> {
        let redraw = previous.is_none_or(|(old, _)| {
            #[cfg(feature = "browser")]
            if old.decks[i].usb_audio != controls.decks[i].usb_audio {
                return true;
            }
            old.focus != controls.focus
        });
        let mut area = None;
        if redraw {
            self.title(i, y, controls, usb);
            area = Some(Area::new(0, y, 240, 18));
        }
        if i == 0 && (redraw || previous.is_some_and(|(_, prior)| lights(prior) != lights(status)))
        {
            let lamp = self.lights(usb.is_some(), BLACK, status);
            area.get_or_insert(lamp);
        }
        if i == 0
            && (redraw || previous.is_some_and(|(old, _)| old.battery_low != controls.battery_low))
        {
            self.battery(usb.is_some(), controls.battery_low)
                .include(&mut area);
        }
        #[cfg(feature = "browser")]
        if i == 1
            && (redraw || previous.is_some_and(|(old, _)| old.crossfader != controls.crossfader))
        {
            let cell = self.crossfader(y, controls.crossfader, usb.is_some());
            area.get_or_insert(cell);
        }
        area
    }

    /// The same unboxed letter and focus triangle identify the deck in
    /// every view and the picker's destination hint.
    pub(super) fn deck_label(&mut self, i: usize, x: u16, y: u16, focus: usize) {
        self.small(x + 3, y, ["A", "B"][i], DECK[i]);
        if focus == i {
            // A 5x9 triangle fits between the letter and a full title.
            for dx in 0..5 {
                self.rect(x + 8 + dx, y + 1 + dx, 1, 9 - 2 * dx, DECK[i]);
            }
        }
    }

    fn title(&mut self, i: usize, y: u16, controls: &Controls, usb: Option<&str>) {
        self.rect(0, y, 240, 18, BLACK);
        self.deck_label(i, 2, y + 4, controls.focus);
        let edge = if usb.is_some() { TITLE_EDGE } else { 105 };
        self.rect(edge, y + 5, 1, 9, EDGE);
        #[cfg(feature = "browser")]
        if let Some(name) = usb {
            if let Some(reason) = controls.decks[i].usb_audio.issue() {
                self.small(44, y + 4, reason, APRICOT);
                self.small(129, y + 4, &crate::browser::label::<21>(name), WHITE);
            } else {
                self.small(108, y + 4, &crate::browser::label::<30>(name), WHITE);
            }
            return;
        }
        self.bold(56, y + 3, ["SILVER BOX", "NIGHT SHIFT"][i], WHITE);
        #[cfg(not(feature = "browser"))]
        self.small(125, y + 4, ["WG", "DJFM"][i], MUTED);
    }

    #[cfg(not(feature = "browser"))]
    pub(super) fn diagnostics(&mut self, h: u16, status: Status) {
        self.rect(0, 0, 240, h, BACK);
        self.bold(
            120,
            3,
            &text(format_args!(
                "DJFM  {} FPS  XR {}",
                status.fps, status.xruns
            )),
            if status.has_dropout() { PEAK } else { MINT },
        );
        self.small(
            120,
            22,
            &text(format_args!("CPU1 PEAK {} / 2901 US", status.render_us)),
            WHITE,
        );
        if h > 38 {
            self.small(120, 38, "RELEASE HOME TO RETURN", MUTED);
        }
    }

    /// A rail fits three doubled 7x13 cells. Drop one of each cell's
    /// two trailing blank columns to leave room for tenths. Draw the
    /// source at the left edge of its final box, then expand from the
    /// bottom right so no write covers a pixel we still need to read.
    /// Return the exclusive right edge for a smaller fractional digit.
    pub(super) fn tempo(&mut self, cx: u16, top: u16, bpm: u32, ink: Ink) -> u16 {
        let mut digits = heapless::String::<3>::new();
        if (1..=999).contains(&bpm) {
            let _ = write!(digits, "{bpm}");
        } else {
            let _ = digits.push_str("--");
        }
        let w = u16::try_from(digits.len() * 7).expect("three digits");
        let width = 2 * w - w / 7;
        let left = cx - width.div_ceil(2);
        self.bold(left + w / 2, top, &digits, ink);
        let base = usize::from(top) * WIDTH + usize::from(left);
        for y in (0..13).rev() {
            for k in (0..usize::from(w)).rev() {
                let pixel = self.0[base + y * WIDTH + k];
                let dst = base + 2 * (y * WIDTH + k) - k / 7;
                let span = if k % 7 == 6 { 1 } else { 2 };
                self.0[dst..dst + span].fill(pixel);
                self.0[dst + WIDTH..dst + WIDTH + span].fill(pixel);
            }
        }
        left + width
    }

    pub(super) fn pitch(&mut self, i: usize, top: u16, pitch: i16) -> Area {
        let x = [0, 240 - RAIL][i];
        self.rect(x, top, RAIL, 13, BLACK);
        let p = pitch.unsigned_abs();
        let sign = if pitch < 0 { '-' } else { '+' };
        self.bold(
            x + RAIL / 2,
            top,
            &text(format_args!("{sign}{}.{}%", p / 10, p % 10)),
            DECK[i],
        );
        Area::new(x, top, RAIL, 13)
    }

    pub(super) fn rail(
        &mut self,
        i: usize,
        start: u16,
        row: u16,
        d: Settings,
        clocks: [u32; 2],
        changed: bool,
    ) -> Area {
        let x = if i == 0 { 0 } else { 240 - RAIL };
        let cx = x + RAIL / 2;
        let c = DECK[i];
        let top = start.midpoint(106);
        if changed {
            self.rect(x, start, RAIL, 240 - start, BLACK);
            self.bold(
                cx,
                top + 2,
                &text(format_args!("{} {}", ["A", "B"][i], motion(d))),
                c,
            );

            // A pitch detent is one part per thousand. Round once.
            let speed = u32::try_from(d.tempo_rate()).expect("positive tempo");
            self.tempo(cx, top + 15, (128 * speed + 500) / 1000, c);
            self.small(cx, top + 41, "BPM", MUTED);
            self.pitch(i, top + 52, d.pitch);
            self.small(cx, 180, "ELAPSED", MUTED);
            self.small(cx, 209, "REMAIN", MUTED);
        }

        let beats = top + 67;
        for b in 0..4 {
            self.rect(
                x + 5 + 10 * b,
                beats,
                8,
                3,
                if (row / 32) % 4 == b { c } else { EDGE },
            );
        }
        for (t, y) in clocks.into_iter().zip([191, 220]) {
            self.rect(x, y, RAIL, 13, BLACK);
            self.bold(
                cx,
                y,
                &text(format_args!("{}:{:02}.{}", t / 600, t / 10 % 60, t % 10)),
                WHITE,
            );
        }
        let first = if changed { start } else { beats };
        Area::new(x, first, RAIL, 240 - first)
    }

    fn dial(&mut self, x: u16, y: u16, value: u8, tick: Ink) {
        let knob = Dial {
            center: wavegraph_ui::Point::new(i32::from(x), i32::from(y)),
            scale: 1,
            pointer: dial_pointer(value, 100),
            colors: DialColors {
                shadow: INK,
                skirt: SKIRT,
                cap: CAP,
                bevel: BEVEL,
                pointer: POINTER,
                tick,
            },
        };
        let _ = knob.paint(&mut Embedded::new(self));
    }

    fn meter_badges(&mut self, y: u16, ctl: &Controls) -> Area {
        let top = y + meter_top(ctl);
        for (i, x) in [3, 220].into_iter().enumerate() {
            let focus = ctl.focus == i;
            self.rect(x, top, 17, 14, DECK[i]);
            if !focus {
                self.rect(x + 1, top + 1, 15, 12, BLACK);
            }
            self.bold(
                x + 8,
                top + 1,
                ["A", "B"][i],
                if focus { INK } else { DECK[i] },
            );
        }
        Area::new(0, top, 240, 14)
    }

    /// Keep the stored drive visible for A/B comparisons. Only the meter
    /// follows the audio worker, so a transient never repaints the dial.
    pub(super) fn master_strip(
        &mut self,
        y: u16,
        ctl: &Controls,
        old: Option<&Controls>,
        [prior, reduction]: [u8; 2],
    ) -> Option<Area> {
        let mut dirty = None;
        if old.is_none() {
            self.rect(0, y, 240, 43, BLACK);
            self.rect(0, y, 240, 13, INK);
            self.rect(1, y + 1, 40, 11, DYNAMICS);
            self.small(21, y + 2, "MASTER", INK);
            self.bold(72, y, "LIMITER", WHITE);
            self.small(56, y + 16, "K1 DRIVE", MUTED);
            self.small(143, y + 17, "GAIN REDUCTION", MUTED);
            dirty = Some(Area::new(0, y, 240, 43));
        }

        let state = |c: &Controls| (c.programmed_drive() != 0, c.master_drive() != 0);
        if old.is_none_or(|p| state(p) != state(ctl)) {
            let (label, hint, fill, ink) = match state(ctl) {
                (false, _) => ("DRY", "TURN K1", EDGE, WHITE),
                (_, false) => ("BYPASS", "SEL ENABLE", EDGE, WHITE),
                _ => ("ON", "SEL BYPASS", DYNAMICS, INK),
            };
            self.rect(104, y + 1, 44, 11, fill);
            self.small(126, y + 2, label, ink);
            self.rect(170, y + 1, 70, 11, INK);
            self.small(205, y + 2, hint, WHITE);
            Area::new(104, y + 1, 136, 11).include(&mut dirty);
        }
        let drive = ctl.programmed_drive();
        if old.is_none_or(|p| p.programmed_drive() != drive) {
            self.rect(0, y + 14, 32, 28, BLACK);
            self.rect(32, y + 27, 48, 13, BLACK);
            let max = u16::from(MAX_DRIVE_DB);
            let percent = (100 * u16::from(drive) + max / 2) / max;
            self.dial(
                16,
                y + 27,
                u8::try_from(percent).expect("drive percentage"),
                DYNAMICS,
            );
            let sign = if drive == 0 { "" } else { "+" };
            self.bold(56, y + 27, &text(format_args!("{sign}{drive} dB")), WHITE);
            Area::new(0, y + 14, 80, 28).include(&mut dirty);
        }
        if old.is_none() || prior != reduction {
            self.rect(192, y + 15, 46, 13, BLACK);
            let sign = if reduction == 0 { "" } else { "-" };
            self.bold(
                215,
                y + 15,
                &text(format_args!("{sign}{reduction} dB")),
                DYNAMICS,
            );
            // One segment per dB, growing leftward from unity at the right.
            for db in 0..MAX_DRIVE_DB {
                let ink = if db < reduction { DYNAMICS } else { EDGE };
                self.rect(224 - 11 * u16::from(db), y + 30, 10, 8, ink);
            }
            Area::new(103, y + 15, 135, 23).include(&mut dirty);
        }
        dirty
    }

    /// Two 56-pixel inserts and two 64-pixel Beat FX controls follow K1-K4.
    /// The route, algorithm, and bypass state sit above depth and interval.
    pub(super) fn strip(
        &mut self,
        y: u16,
        ctl: &Controls,
        old: Option<&Controls>,
        [prior, applied]: [Option<u8>; 2],
    ) -> Option<Area> {
        if ctl.bank == Bank::Mix {
            if let Some(p) = old
                && p.decks.map(|d| d.gain) == ctl.decks.map(|d| d.gain)
                && indicators(p) == indicators(ctl)
            {
                // A focus change only needs the rows shared with the meters.
                return (p.focus != ctl.focus).then(|| self.meter_badges(y, ctl));
            }
            self.rect(0, y, 240, 30, BLACK);
            self.rect(0, y, 240, 1, EDGE);
            for (d, x) in ctl.decks.iter().zip([102, 136]) {
                self.dial(x, y + 14, d.gain, MUTED);
            }
            self.meter_badges(y, ctl);
            for (i, (ch, beat)) in indicators(ctl).into_iter().enumerate() {
                if !ch.is_empty() || !beat.is_empty() {
                    let pair = text(format_args!("{ch}  {beat}"));
                    self.small([45, 194][i], y + 19, pair.trim(), DECK[i]);
                }
            }
            return Some(Area::new(0, y, 240, 30));
        }

        // A pad can switch decks without changing any knob value. Repaint
        // both the old and new backgrounds, stopping above the meters.
        let targets = fx_targets(ctl);
        let remapped = old.is_some_and(|p| fx_targets(p) != targets);
        let fill = |x| match targets.highlight {
            Some((left, ink)) if left == x => Some(ink),
            _ => None,
        };
        let mut dirty = None;
        if old.is_none() {
            self.rect(0, y, 240, 43, BLACK);
            dirty = Some(Area::new(0, y, 240, 43));
        }
        let i = ctl.insert_deck();
        for (x, channel) in [(0, Channel::Filter), (56, Channel::Reverb)] {
            let amount = ctl.decks[i].insert_amount(channel);
            if remapped
                || old.is_none_or(|p| {
                    p.insert_deck() != i || p.decks[i].insert_amount(channel) != amount
                })
            {
                self.insert(x, y, i, channel, amount, fill(x));
                Area::new(x, y, 56, 43).include(&mut dirty);
            }
        }
        let fx = ctl.edited_fx();
        let display = |b: BeatFx| (b.route, b.beat, b.enabled);
        if remapped || old.is_none_or(|p| display(p.edited_fx()) != display(fx)) {
            let selected = targets.highlight.is_some() && fx.route != Route::Master;
            self.assignment(y, fx, selected);
            Area::new(112, y, 128, 13).include(&mut dirty);
        }
        let interval = |b: BeatFx, actual: Option<u8>| {
            let audible = match b.beat {
                Beat::Echo | Beat::Spiral if b.enabled => actual.unwrap_or(b.division),
                _ => b.division,
            };
            (b.division, b.max_division(), audible)
        };
        let current = interval(fx, applied);
        if remapped || old.is_none_or(|p| interval(p.edited_fx(), prior) != current) {
            // The pointer follows the physical control. Report the actual
            // interval when a slow track needs a shorter synchronized tap.
            let max = u16::from(fx.max_division());
            let scaled = u16::from(fx.division).min(max) * 100;
            let value = u8::try_from((scaled + max / 2) / max).expect("beat percentage");
            let audible = current.2;
            let name = if audible < fx.division { "FIT" } else { "BEAT" };
            let label = crate::division_label(audible);
            self.beat_control(176, y + 13, value, name, label, fill(176));
            Area::new(176, y + 13, 64, 30).include(&mut dirty);
        }
        if remapped || old.is_none_or(|p| p.edited_fx().depth != fx.depth) {
            let label = text(format_args!("{}%", fx.depth));
            self.beat_control(112, y + 13, fx.depth, "DEPTH", &label, fill(112));
            Area::new(112, y + 13, 64, 30).include(&mut dirty);
        }
        if dirty.is_some() {
            // Keep a uniform side stripe for the other deck, even when
            // both knobs address the same cell. A left, B right.
            for (i, left) in targets.left.into_iter().enumerate() {
                let Some(x) = left else { continue };
                if targets.highlight != Some((x, DECK[i])) {
                    let width = if x < 112 { 56 } else { 64 };
                    self.rect(x + [0, width - 2][i], y + 16, 2, 24, DECK[i]);
                }
            }
        }
        self.equalizer(y + 43, ctl, old, &mut dirty);
        dirty
    }

    /// Match the three band centers to K1-K3. The fourth cell identifies
    /// the focused deck and the row currently addressed by the encoders.
    fn equalizer(
        &mut self,
        y: u16,
        ctl: &Controls,
        old: Option<&Controls>,
        dirty: &mut Option<Area>,
    ) {
        use wavegraph_ui::{Painter, Point};
        let focus = ctl.focus;
        let accent = DECK[focus];
        let redraw = old.is_none_or(|p| p.focus != focus || p.eq_row != ctl.eq_row);
        for (i, (x, w, name)) in [(0, 56, "LOW"), (56, 56, "MID"), (112, 64, "HIGH")]
            .into_iter()
            .enumerate()
        {
            let db = ctl.decks[focus].eq[i];
            if !redraw && old.is_some_and(|p| p.decks[focus].eq[i] == db) {
                continue;
            }
            self.rect(x, y, w, EQ_HEIGHT, if ctl.eq_row { accent } else { PLATE });
            self.rect(x + w - 1, y, 1, EQ_HEIGHT, BLACK);
            let mut face = Embedded::new(self);
            let center = Point::new(i32::from(x) + 9, i32::from(y) + 8);
            let _ = face.fill_circle(Point::new(center.x - 8, center.y - 8), 17, SKIRT);
            let _ = face.fill_circle(Point::new(center.x - 7, center.y - 7), 15, CAP);
            let tip = dial_pointer((db + 12).unsigned_abs(), 24);
            let _ = face.stroke_line(
                center,
                Point::new(center.x + tip.x, center.y + tip.y),
                2,
                POINTER,
            );
            let cx = x + (w + 18) / 2;
            self.small(cx, y, name, if ctl.eq_row { INK } else { accent });
            let sign = if db > 0 { "+" } else { "" };
            self.small(
                cx,
                y + 8,
                &text(format_args!("{sign}{db} dB")),
                if ctl.eq_row { INK } else { WHITE },
            );
            Area::new(x, y, w, EQ_HEIGHT).include(dirty);
        }
        if redraw {
            self.rect(176, y, 64, EQ_HEIGHT, PLATE);
            let label = ["EQ A", "EQ B"][focus];
            for (x, w, label, selected) in
                [(178, 23, "FX", !ctl.eq_row), (203, 35, label, ctl.eq_row)]
            {
                self.rect(x, y + 2, w, 14, if selected { accent } else { EDGE });
                self.small(x + w / 2, y + 4, label, if selected { INK } else { WHITE });
            }
            Area::new(176, y, 64, EQ_HEIGHT).include(dirty);
        }
    }

    fn insert(
        &mut self,
        x: u16,
        y: u16,
        i: usize,
        channel: Channel,
        amount: i8,
        fill: Option<Ink>,
    ) {
        let cx = x + 27;
        let selected = fill.is_some();
        self.rect(x, y, 56, 43, fill.unwrap_or(BLACK));
        self.rect(x + 55, y, 1, 43, BLACK);
        let name = text(format_args!("{} {}", ["A", "B"][i], channel_name(channel)));
        self.small(cx, y, &name, if selected { INK } else { DECK[i] });
        let position = if channel == Channel::Filter {
            amount + 50
        } else {
            amount
        };
        let tick = if selected { INK } else { MUTED };
        self.dial(cx, y + 21, position.unsigned_abs(), tick);
        let label = match (channel, amount) {
            (_, 0) => text(format_args!("DRY")),
            (Channel::Filter, p) => text(format_args!(
                "{} {}%",
                if p < 0 { "LP" } else { "HP" },
                p.unsigned_abs() * 2
            )),
            (_, p) => text(format_args!("{p}%")),
        };
        self.small(cx, y + 33, &label, if selected { INK } else { WHITE });
    }

    fn assignment(&mut self, y: u16, fx: BeatFx, selected: bool) {
        // Keep the route and bypass lamps at fixed positions. Even
        // MASTER and FLANGER fit side by side in the shared readout.
        let (route, color) = match fx.route {
            Route::A => ("DECK A", MINT),
            Route::B => ("DECK B", APRICOT),
            Route::Master => ("MASTER", DELAY),
        };
        self.rect(112, y, 128, 13, INK);
        self.rect(113, y + 1, 40, 11, color);
        self.small(133, y + 2, route, INK);
        if selected {
            self.rect(154, y, 58, 13, color);
        }
        let ink = if selected { INK } else { WHITE };
        self.bold(183, y, beat_name(fx.beat), ink);
        self.rect(213, y + 1, 26, 11, if fx.enabled { LIVE } else { EDGE });
        if fx.enabled {
            self.small(226, y + 2, "ON", INK);
        } else {
            self.small(226, y + 2, "OFF", WHITE);
        }
    }

    fn beat_control(
        &mut self,
        x: u16,
        y: u16,
        value: u8,
        name: &str,
        label: &str,
        fill: Option<Ink>,
    ) {
        self.rect(x, y, 64, 30, fill.unwrap_or(BLACK));
        let tick = if fill.is_some() { INK } else { MUTED };
        self.dial(x + 15, y + 14, value, tick);
        self.small(x + 47, y + 3, name, tick);
        let ink = if fill.is_some() { INK } else { WHITE };
        self.bold(x + 47, y + 14, label, ink);
    }

    pub(super) fn meters(&mut self, y: u16, ctl: &Controls, levels: [[u8; 2]; 2]) -> Area {
        let (first, inset, pitch, h) = if ctl.bank != Bank::Mix {
            let extra = if ctl.bank == Bank::Fx { EQ_HEIGHT } else { 0 };
            (y + 44 + extra, 0, 6, 2)
        } else {
            // A 17-pixel badge and a four-pixel gap leave room for
            // all 20 segments on a three-pixel pitch before the knobs.
            (y + meter_top(ctl), 24, 3, 6)
        };
        for (i, deck) in levels.into_iter().enumerate() {
            for (channel, level) in deck.into_iter().enumerate() {
                let y = first + if channel == 0 { 0 } else { h + 1 };
                // Use a ceiling so the first segment registers activity.
                let count = (u16::from(level) * 20).div_ceil(255);
                for j in 0..20 {
                    let x = inset + j * pitch;
                    let x = if i == 0 { x } else { 240 - x - (pitch - 1) };
                    let color = match j {
                        0..14 => LIVE,
                        14..18 => HOT,
                        _ => PEAK,
                    };
                    self.rect(x, y, pitch - 1, h, if j < count { color } else { EDGE });
                }
            }
        }
        Area::new(0, first, 240, 2 * h + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "browser")]
    #[test]
    fn titles_keep_the_focus_triangle_and_all_30_cells_when_play_toggles() {
        let paused = Controls::new();
        let status = Status::default();
        let name = "012345678901234567890123456789";
        for (i, letter) in ["A", "B"].into_iter().enumerate() {
            let mut frame = blank();
            let mut canvas = Canvas(&mut frame);
            canvas.header(i, 0, Some(name), (&paused, &status), None);
            let original = *canvas.0;

            // Both the focused and unfocused deck keep their identity.
            let mut expected = original;
            let mut reference = Canvas(&mut expected);
            reference.rect(0, 0, TITLE_EDGE, 18, BLACK);
            reference.small(5, 4, letter, DECK[i]);
            if i == paused.focus {
                for (dx, height) in [9, 7, 5, 3, 1].into_iter().enumerate() {
                    let dx = u16::try_from(dx).expect("five columns");
                    reference.rect(10 + dx, 5 + dx, 1, height, DECK[i]);
                }
            }
            reference.small(108, 4, name, WHITE);
            assert!(canvas.0 == reference.0);
            assert_eq!(canvas.0[9 * WIDTH + 198], EDGE);

            // Playback alone neither invalidates the title nor changes
            // its appearance when another event forces a full redraw.
            let mut playing = paused;
            playing.decks[i].playing = true;
            let still = (&paused, &status);
            let live = (&playing, &status);
            assert_eq!(canvas.header(i, 0, Some(name), live, Some(still)), None);
            canvas.header(i, 0, Some(name), live, None);
            assert!(*canvas.0 == original);
            assert_eq!(canvas.header(i, 0, Some(name), still, Some(live)), None);
            assert!(*canvas.0 == original);
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn low_battery_preserves_the_usb_title_and_both_lamps() {
        let mut ctl = Controls::new();
        let mut status = Status {
            link: LinkState::Ready(true),
            ..Status::default()
        };
        status.refill(true, None, 0);
        let title = Some("A LONG TITLE THAT USES ALL 30 CELLS");
        let mut frame = [BLACK; WIDTH * WIDTH];
        let _ = Canvas(&mut frame).header(0, 0, title, (&ctl, &status), None);
        let original = frame;
        let old = ctl;
        ctl.battery_low = true;
        let mut canvas = Canvas(&mut frame);
        let dirty = canvas.header(0, 0, title, (&ctl, &status), Some((&old, &status)));
        assert_eq!(dirty, Some(Area::new(204, 5, 11, 6)));
        assert_eq!(canvas.0[5 * WIDTH + 204], RED);
        assert_eq!(canvas.0[8 * WIDTH + 207], RED);
        assert_eq!(canvas.0[8 * WIDTH + 222], GREEN);
        assert_eq!(canvas.0[8 * WIDTH + 233], AMBER);
        let dirty = canvas.header(0, 0, title, (&old, &status), Some((&ctl, &status)));
        assert_eq!(dirty, Some(Area::new(204, 5, 11, 6)));
        assert!(frame == original);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn last_disconnect_leaves_both_current_sources_visible() {
        let mut status = Status {
            sources: [*b"F+", *b"M-"],
            usb_fault: [b' '; 32],
            ..Status::default()
        };
        let fault = b"USB AUDIO DISCONNECTED";
        status.usb_fault[..fault.len()].copy_from_slice(fault);
        let (line, color) = source_line(text(format_args!("RX0 TX0 GAPS0")), &status);
        assert_eq!(line.as_str(), "LAST USB AUDIO DISCONNECTED A:F+ B:M-");
        assert_eq!(color, APRICOT);
    }

    #[test]
    fn eq_updates_only_changed_bands_and_switches_rows_without_stale_pixels() {
        let mut ctl = Controls::new();
        ctl.bank = Bank::Fx;
        let mut screen = Screen::new();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut fresh = frame;
        let status = Status::default();
        screen.draw(&mut frame, &ctl, status);
        let mut lcd = frame;
        for (step, x, w) in [
            (0, 0, 240),
            (1, 0, 56),
            (2, 56, 56),
            (3, 112, 64),
            (4, 0, 240),
        ] {
            match step {
                0 => ctl.eq_row = true,
                1 => ctl.decks[0].eq[0] = -12,
                2 => ctl.decks[0].eq[1] = 12,
                3 => ctl.decks[0].eq[2] = -8,
                _ => ctl.eq_row = false,
            }
            let area = Area::new(x, 81, w, 18);
            assert_eq!(
                screen.draw(&mut frame, &ctl, status),
                [None, Some(area), None, None, None, None]
            );
            for y in 81..99 {
                let left = y * WIDTH + usize::from(x);
                let span = left..left + usize::from(w);
                lcd[span.clone()].copy_from_slice(&frame[span]);
            }
            Screen::new().draw(&mut fresh, &ctl, status);
            assert!(lcd == fresh, "stale EQ row after {step}");
            assert_eq!(screen.draw(&mut frame, &ctl, status), [None; 6]);
        }
    }

    #[test]
    fn mix_identifies_the_live_route_and_keeps_insert_amounts_separate() {
        let mut ctl = Controls::new();
        ctl.decks[0].amount = -15;
        ctl.decks[1].amount = 12;
        ctl.fx.unit_mut(Route::A).beat = Beat::Spiral;
        ctl.fx.enable(Route::A, true);
        assert_eq!(indicators(&ctl), [("LP", "SPIRAL"), ("HP", "")]);
        ctl.fx.enable(Route::B, true);
        assert_eq!(indicators(&ctl), [("LP", "SPIRAL"), ("HP", "ECHO")]);
        ctl.fx.unit_mut(Route::Master).beat = Beat::Spiral;
        ctl.fx.enable(Route::Master, true);
        assert_eq!(indicators(&ctl), [("LP", "M SPIRAL"), ("HP", "M SPIRAL")]);
        ctl.fx.enable(Route::Master, false);
        assert_eq!(indicators(&ctl), [("LP", ""), ("HP", "")]);
        #[cfg(feature = "browser")]
        {
            ctl.decks[0].select_insert(Channel::Reverb);
            assert_eq!(indicators(&ctl)[0].0, "LP");
            ctl.decks[0].amount = 30;
            assert_eq!(indicators(&ctl)[0].0, "L+R");
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn fx_markers_move_independently_and_leave_no_stale_accents() {
        use wavegraph_controller::panel::FxPad;
        let mut ctl = Controls::new();
        ctl.enter_fx(0);
        ctl.enter_fx(1);
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        Canvas(&mut frame).strip(56, &ctl, None, [None; 2]);
        assert_eq!(frame[72 * WIDTH], Rgb565::from(DECK[0]));
        for (i, pad, columns) in [
            (0, FxPad::Two, [56, 54]),
            (0, FxPad::Three, [112, 54]),
            (1, FxPad::Four, [112, 238]),
            (1, FxPad::Three, [112, 174]),
            (1, FxPad::One, [112, 54]),
            (0, FxPad::One, [0, 54]),
        ] {
            let old = ctl;
            ctl.fx_pad(i, pad);
            assert_eq!(
                Canvas(&mut frame).strip(56, &ctl, Some(&old), [None; 2]),
                Some(Area::new(0, 56, 240, 43))
            );
            for (x, ink) in columns.into_iter().zip(DECK) {
                assert_eq!(frame[72 * WIDTH + x], Rgb565::from(ink));
            }
            let mut fresh = [Rgb565::BLACK; WIDTH * WIDTH];
            Canvas(&mut fresh).strip(56, &ctl, None, [None; 2]);
            assert!(frame == fresh);
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn beat_pads_recolor_the_whole_assigned_cell_without_rebinding() {
        use wavegraph_controller::panel::{FxPad, FxSelector};

        let mut ctl = Controls::new();
        for i in 0..2 {
            ctl.fx_pad(i, FxPad::Three);
        }
        let knobs = ctl.fx_knobs();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        Canvas(&mut frame).strip(56, &ctl, None, [None; 2]);
        for (pad, beat) in [
            (FxSelector::Five, Beat::Echo),
            (FxSelector::Six, Beat::Flanger),
            (FxSelector::Seven, Beat::Spiral),
            (FxSelector::Eight, Beat::Slicer),
        ] {
            // Both decks have the same depth. Only the owner changes.
            for (i, color) in DECK.into_iter().enumerate() {
                let old = ctl;
                ctl.select_beat(i, pad);
                assert_eq!(ctl.fx_knobs(), knobs);
                assert_eq!(ctl.edited_fx().beat, beat);
                Canvas(&mut frame).strip(56, &ctl, Some(&old), [None; 2]);
                for (x, y) in [(155, 58), (115, 70), (172, 70), (115, 97), (172, 97)] {
                    assert_eq!(frame[y * WIDTH + x], Rgb565::from(color));
                }
                assert_eq!(frame[72 * WIDTH + 127], Rgb565::from(INK));
                for x in [4, 60, 180] {
                    assert_eq!(frame[70 * WIDTH + x], Rgb565::BLACK);
                }
                let mut fresh = [Rgb565::BLACK; WIDTH * WIDTH];
                Canvas(&mut fresh).strip(56, &ctl, None, [None; 2]);
                assert!(frame == fresh);
            }
        }
        let old = ctl;
        ctl.editor = Route::Master;
        Canvas(&mut frame).strip(56, &ctl, Some(&old), [None; 2]);
        assert_eq!(frame[70 * WIDTH + 115], Rgb565::BLACK);
        assert_eq!(frame[58 * WIDTH + 155], Rgb565::from(INK));
    }

    #[test]
    fn master_drive_and_reduction_leave_held_waveforms_and_deck_meters_alone() {
        use fm1_controls::{Button, Encoder};

        let mut ctl = Controls::new();
        let mut status = Status {
            rows: [37, 1290],
            levels: [[255, 160], [110, 72]],
            ..Status::default()
        };
        let mut screen = Screen::new();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut fresh = frame;
        ctl.bank = Bank::Fx;
        screen.draw(&mut frame, &ctl, status);
        let mut lcd = frame;
        let editor = Area::new(0, 56, 240, 43);
        let meter = Area::new(103, 71, 135, 23);
        let header = Area::new(104, 57, 136, 11);
        for (press, drive, reduction, area) in [
            (Some(Button::Glo), 0, 0, editor),
            (None, 6, 0, Area::new(0, 57, 240, 41)),
            (None, 6, 0, Area::new(0, 70, 80, 28)),
            (None, 0, 12, meter),
            (None, 0, 4, meter),
            (Some(Button::Sel), 0, 4, header),
            (None, 0, 0, meter),
            (Some(Button::Sel), 0, 0, header),
            (Some(Button::Fx), 0, 0, editor),
        ] {
            ctl.apply(
                |button| Some(button) == press,
                |_| false,
                |encoder| if encoder == Encoder::Knob1 { drive } else { 0 },
            );
            status.reduction_db = reduction;
            let dirty = screen.draw(&mut frame, &ctl, status);
            let (strip, titles) = match press {
                Some(Button::Glo) => (area, Some(Area::new(0, 0, 240, 56))),
                Some(Button::Fx) => (Area::new(0, 38, 240, 61), Some(Area::new(0, 0, 240, 38))),
                _ => (area, None),
            };
            assert_eq!(dirty, [None, Some(strip), None, None, titles, None]);
            for change in dirty.into_iter().flatten() {
                for row in change.y..change.y + change.h {
                    let x = usize::from(row) * WIDTH + usize::from(change.x);
                    let span = x..x + usize::from(change.w);
                    lcd[span.clone()].copy_from_slice(&frame[span]);
                }
            }
            Screen::new().draw(&mut fresh, &ctl, status);
            assert!(lcd == fresh, "stale pixels after {area:?}");
            if ctl.bank == Bank::Master {
                for db in 0..MAX_DRIVE_DB {
                    let ink = if db < reduction { DYNAMICS } else { EDGE };
                    assert_eq!(lcd[86 * WIDTH + 224 - 11 * usize::from(db)], ink);
                }
            }
            assert_eq!(screen.draw(&mut frame, &ctl, status), [None; 6]);
        }
    }

    #[test]
    fn fitted_interval_repaints_without_a_knob_event() {
        let mut ctl = Controls::new();
        ctl.bank = Bank::Fx;
        ctl.fx.enable(Route::A, true);
        ctl.fx.unit_mut(Route::A).division = 5;
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        Canvas(&mut frame).strip(56, &ctl, None, [None, Some(5)]);
        let original = frame;
        for (before, after) in [(5, 4), (4, 5)] {
            let intervals = [Some(before), Some(after)];
            assert_eq!(
                Canvas(&mut frame).strip(56, &ctl, Some(&ctl), intervals),
                Some(Area::new(176, 69, 64, 30))
            );
            assert_eq!(frame == original, after == 5);
        }
        assert_eq!(ctl.edited_fx().division, 5);
    }

    #[test]
    fn each_encoder_repaints_its_own_control_without_touching_the_meters() {
        let mut ctl = Controls::new();
        ctl.bank = Bank::Fx;
        ctl.fx.enable(Route::A, true);
        let mut screen = Screen::new();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut lcd = frame;
        let mut fresh = frame;
        let mut status = Status::default();
        for step in 0..10 {
            match step {
                1 => {
                    ctl.editor = Route::Master;
                    ctl.fx.enable(Route::Master, true);
                }
                2 => ctl.decks[0].amount = -30,
                3 => ctl.decks[0].other_amount = 25,
                4 => ctl.fx.unit_mut(Route::Master).beat = Beat::Flanger,
                5 => ctl.fx.unit_mut(Route::Master).division = 7,
                6 => ctl.fx.unit_mut(Route::Master).depth = 100,
                7 => ctl.fx.enable(Route::Master, false),
                8 => {
                    ctl.editor = Route::B;
                    status.levels[1] = [200, 255];
                }
                9 => ctl.bank = Bank::Mix,
                _ => {}
            }
            let areas = screen.draw(&mut frame, &ctl, status);
            if let Some(area) = match step {
                1 | 7 => Some(Area::new(112, 38, 128, 13)),
                2 => Some(Area::new(0, 38, 56, 43)),
                3 => Some(Area::new(56, 38, 56, 43)),
                4 => Some(Area::new(112, 38, 128, 43)),
                5 => Some(Area::new(176, 51, 64, 30)),
                6 => Some(Area::new(112, 51, 64, 30)),
                8 => Some(Area::new(0, 38, 240, 67)),
                _ => None,
            } {
                assert_eq!(areas, [None, Some(area), None, None, None, None]);
            }
            for area in areas.into_iter().flatten() {
                for row in area.y..area.y + area.h {
                    let x = usize::from(row) * WIDTH + usize::from(area.x);
                    let span = x..x + usize::from(area.w);
                    lcd[span.clone()].copy_from_slice(&frame[span]);
                }
            }
            if step < 9 {
                let route = match ctl.editor {
                    Route::A => MINT,
                    Route::B => APRICOT,
                    Route::Master => DELAY,
                };
                assert_eq!(lcd[40 * WIDTH + 114], route);
                assert_eq!(
                    lcd[40 * WIDTH + 214],
                    if ctl.edited_fx().enabled { LIVE } else { EDGE }
                );
            }
            Screen::new().draw(&mut fresh, &ctl, status);
            assert!(lcd == fresh, "stale mixer transfer in step {step}");
            assert_eq!(screen.draw(&mut frame, &ctl, status), [None; 6]);
        }
    }
}
