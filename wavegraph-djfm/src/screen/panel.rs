//! Fixed-size panels share one pair of clocks and one set of meter readings.
//! In the effects bank, replace the two gain knobs with four effect knobs.
//! The stereo meters shrink into the bottom six rows of that panel.
use super::*;
#[cfg(feature = "hercules")]
use crate::radio::LinkState;

fn text(args: core::fmt::Arguments<'_>) -> heapless::String<40> {
    let mut out = heapless::String::new();
    out.write_fmt(args).expect("at most forty display cells");
    out
}

fn beat_name(beat: Beat) -> &'static str {
    match beat {
        Beat::Echo => "ECHO",
        Beat::Flanger => "FLANGER",
        Beat::Slicer => "SLICER",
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
    #[cfg(feature = "hercules")]
    let bend = bend + i16::from(d.bend);
    match (d.scrub, bend.signum(), d.playing) {
        (-1, _, _) => "REV",
        (1, _, _) => "FWD",
        #[cfg(feature = "hercules")]
        (_, _, _) if d.hold => "HOLD",
        (_, -1, true) => "DRAG",
        (_, 1, true) => "PUSH",
        (_, _, true) => "PLAY",
        _ => "STOP",
    }
}

/// Keep active effect indicators visible after returning to MIX.
pub(super) fn indicators(d: Settings) -> (&'static str, &'static str) {
    let ch = match (d.channel, d.amount) {
        (_, 0) => "",
        (Channel::Reverb, _) => "RV",
        (_, a) if a < 0 => "LP",
        _ => "HP",
    };
    let beat = if d.enabled {
        match d.beat {
            Beat::Echo => "ECHO",
            Beat::Flanger => "FLNG",
            Beat::Slicer => "SLICE",
        }
    } else {
        ""
    };
    (ch, beat)
}

fn title_background(focus: bool) -> Rgb565 {
    if focus { SELECTED_PLATE } else { PLATE }
}

/// The ten-cell label stays visible while mixing. HOME has room for the
/// encryption state, pairing error code, and retry button.
#[cfg(feature = "hercules")]
fn link_label(link: LinkState, home: bool) -> (heapless::String<40>, Rgb565) {
    let warning = rgb565(rack::PEAK);
    let (label, color) = match link {
        LinkState::Off => ("BLE OFF", MUTED),
        LinkState::Scanning => ("BLE SCAN", APRICOT),
        LinkState::Connecting if home => ("BLE CONNECTING", APRICOT),
        LinkState::Connecting => ("BLE LINK", APRICOT),
        LinkState::Discovering if home => ("BLE DISCOVERING MIDI", APRICOT),
        LinkState::Discovering => ("MIDI SCAN", APRICOT),
        LinkState::Ready(true) if home => ("BLE MIDI ENCRYPTED", MINT),
        LinkState::Ready(false) if home => ("BLE MIDI UNENCRYPTED", APRICOT),
        LinkState::Ready(true) => ("BLE ENC", MINT),
        LinkState::Ready(false) => ("BLE OPEN", APRICOT),
        LinkState::PairFailed(code) if home => {
            return (
                text(format_args!("BLE PAIR FAILED {code:02X}  ENV TO RETRY")),
                warning,
            );
        }
        LinkState::Passkey(key @ 0..=999_999) => {
            return (text(format_args!("KEY {key:06}")), WHITE);
        }
        LinkState::PairFailed(_) => ("ENV RETRY", warning),
        LinkState::Reset if home => ("BLE STOP FAILED  RESTART FM-1", warning),
        LinkState::Failed(error) if home => {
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
        LinkState::Reset | LinkState::Failed(_) | LinkState::Passkey(_) => ("BLE FAULT", warning),
    };
    (text(format_args!("{label}")), color)
}

#[cfg(feature = "hercules")]
impl Canvas<'_> {
    pub(super) fn controller(
        &mut self,
        i: usize,
        y: u16,
        focus: bool,
        link: LinkState,
        crossfader: u8,
        usb: bool,
    ) -> Area {
        // Reclaim the demo FX indicators for longer library titles.
        let left = if usb { 176 } else { 107 };
        let cell = Area::new(left, y + 3, 60, 12);
        self.rect(cell.x, cell.y, cell.w, cell.h, title_background(focus));
        if i == 0 {
            let (label, color) = link_label(link, false);
            self.small(left + 30, y + 4, &label, color);
        } else {
            // Round the MIDI range 0..127 onto a 36px throw. Both center
            // values 63 and 64 land on the middle tick.
            let x = left + 12 + (u16::from(crossfader.min(127)) * 36 + 63) / 127;
            self.small(left + 4, y + 4, "A", MINT);
            self.small(left + 56, y + 4, "B", APRICOT);
            self.rect(left + 12, y + 8, 37, 2, EDGE);
            self.rect(left + 30, y + 5, 1, 8, MUTED);
            self.rect(x - 2, y + 4, 5, 10, WHITE);
            self.rect(x, y + 5, 1, 8, INK);
        }
        cell
    }

    pub(super) fn diagnostics(&mut self, h: u16, status: Status) {
        use wavegraph_ui::embedded_graphics::mono_font::ascii::FONT_5X8;
        let (font, top, step) = if h > 38 {
            (&FONT_6X10, 3, 13)
        } else {
            (&FONT_5X8, 1, 9)
        };
        self.rect(0, 0, 240, h, BACK);
        #[cfg(not(feature = "browser"))]
        let fps = text(format_args!(
            "DJFM  {} FPS  XR {}",
            status.fps, status.xruns
        ));
        #[cfg(feature = "browser")]
        let fps = text(format_args!(
            "DJFM {} FPS XR {} BUF {}",
            status.fps, status.xruns, status.starvation
        ));
        let peak = text(format_args!("CPU1 PEAK {} / 2901 US", status.render_us));
        let (link, color) = link_label(status.link, true);
        // A click and both LOAD presses fit together, newest on the left.
        // Leave pairing errors and reconnect instructions visible.
        #[cfg(feature = "browser")]
        let link = if matches!(status.link, LinkState::Ready(_)) && status.midi[0][0] != 0 {
            let (mut line, _) = link_label(status.link, false);
            let _ = line.push_str(" MIDI");
            for [status, key, value] in status.midi {
                if status != 0 {
                    let _ = write!(line, " {status:02X}{key:02X}{value:02X}");
                }
            }
            line
        } else {
            link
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
            if status.xruns > 0 {
                rgb565(rack::PEAK)
            } else {
                MINT
            },
        );
        self.label(120, top + step, font, &peak, WHITE);
        self.label(120, top + 2 * step, font, &link, color);
        #[cfg(feature = "browser")]
        if status.usb_fault[0] != 0 {
            let fault = core::str::from_utf8(&status.usb_fault).unwrap_or("USB ERROR");
            self.label(120, top + 3 * step, font, fault.trim_end(), APRICOT);
            return;
        }
        self.label(120, top + 3 * step, font, &midi, WHITE);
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

impl Canvas<'_> {
    pub(super) fn title(&mut self, i: usize, y: u16, d: Settings, focus: bool, usb: Option<&str>) {
        let c = DECK[i];
        let bg = title_background(focus);
        self.rect(0, y, 240, 18, bg);
        self.rect(3, y + 2, 17, 14, c);
        if !focus {
            self.rect(4, y + 3, 15, 12, bg);
        }
        self.bold(11, y + 3, ["A", "B"][i], if focus { INK } else { c });
        #[cfg(feature = "browser")]
        if let Some(name) = usb {
            if d.playing {
                for k in 0_u16..6 {
                    let indent = k.div_ceil(2);
                    self.rect(23 + k, y + 5 + indent, 1, 9 - 2 * indent, c);
                }
            }
            if let Some(reason) = d.usb_audio.issue() {
                self.small(44, y + 4, reason, APRICOT);
                self.small(119, y + 4, &crate::browser::label::<17>(name), WHITE);
            } else {
                self.small(101, y + 4, &crate::browser::label::<23>(name), WHITE);
            }
            self.rect(173, y + 5, 1, 9, EDGE);
            return;
        }
        #[cfg(not(feature = "browser"))]
        let _ = usb;
        self.bold(62, y + 3, ["SILVER BOX", "NIGHT SHIFT"][i], WHITE);
        self.rect(105, y + 5, 1, 9, EDGE);
        #[cfg(not(feature = "hercules"))]
        self.small(137, y + 4, ["WAVEGRAPH", "DJFM"][i], MUTED);

        let (ch, beat) = indicators(d);
        if !ch.is_empty() || !beat.is_empty() {
            self.rect(169, y + 3, 52, 12, INK);
            let pair = text(format_args!("{ch} {beat}"));
            self.small(195, y + 4, pair.trim(), c);
        }
        if d.playing {
            for k in 0_u16..8 {
                let indent = k.div_ceil(2);
                self.rect(227 + k, y + 5 + indent, 1, 9 - 2 * indent, c);
            }
        } else {
            self.rect(227, y + 5, 3, 9, MUTED);
            self.rect(232, y + 5, 3, 9, MUTED);
        }
    }

    #[cfg(not(feature = "hercules"))]
    pub(super) fn diagnostics(&mut self, h: u16, status: Status) {
        self.rect(0, 0, 240, h, BACK);
        self.bold(
            120,
            3,
            &text(format_args!(
                "DJFM  {} FPS  XR {}",
                status.fps, status.xruns
            )),
            if status.xruns > 0 {
                rgb565(rack::PEAK)
            } else {
                MINT
            },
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
            self.rect(x, start, RAIL, 240 - start, BACK);
            self.bold(
                cx,
                top + 2,
                &text(format_args!("{} {}", ["A", "B"][i], motion(d))),
                c,
            );

            // A pitch detent is one part per thousand. Double the 7x13
            // glyphs by traversing the source from the bottom right so
            // the 42x26 BPM number expands in place inside its 48px rail.
            let bpm = (128 * (1000 + i32::from(d.pitch)) + 500) / 1000;
            self.bold(cx - 11, top + 15, &text(format_args!("{bpm}")), WHITE);
            let base = usize::from(top + 15) * WIDTH + usize::from(cx - 21);
            for y in (0..13).rev() {
                for k in (0..21).rev() {
                    let pixel = self.0[base + y * WIDTH + k];
                    let dst = base + 2 * (y * WIDTH + k);
                    self.0[dst..dst + 2].fill(pixel);
                    self.0[dst + WIDTH..dst + WIDTH + 2].fill(pixel);
                }
            }
            self.small(cx, top + 41, "BPM", MUTED);
            let p = d.pitch.unsigned_abs();
            self.bold(
                cx,
                top + 52,
                &text(format_args!(
                    "{}{}.{}%",
                    if d.pitch < 0 { '-' } else { '+' },
                    p / 10,
                    p % 10
                )),
                c,
            );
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
            self.rect(x, y, RAIL, 13, BACK);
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

    fn dial(&mut self, x: u16, y: u16, value: u8) {
        let silver = palette::TB303_DIAL;
        let knob = Dial {
            center: wavegraph_ui::Point::new(i32::from(x), i32::from(y)),
            scale: 1,
            pointer: dial_pointer(value, 100),
            colors: DialColors {
                shadow: INK,
                skirt: rgb565(silver.skirt),
                cap: rgb565(silver.cap),
                bevel: rgb565(silver.bevel),
                pointer: rgb565(silver.pointer),
                tick: MUTED,
            },
        };
        let _ = knob.paint(&mut Embedded::new(self));
    }

    pub(super) fn strip(&mut self, y: u16, ctl: &Controls) {
        if ctl.bank == Bank::Mix {
            self.rect(0, y, 240, 30, PLATE);
            self.rect(0, y, 240, 1, EDGE);
            self.rect(119, y + 3, 2, 24, INK);
            for (d, x) in ctl.decks.iter().zip([102, 136]) {
                self.dial(x, y + 14, d.gain);
            }
            self.rect(4, y + 6, 83, 17, Rgb565::BLACK);
            self.rect(153, y + 6, 83, 17, Rgb565::BLACK);
            return;
        }

        // The inner knobs always address Beat FX. Editing changes only
        // the proposed assignment while the title reports the live slot.
        self.rect(0, y, 240, 50, Rgb565::BLACK);
        for k in 0..4 {
            let i = k / 2;
            let d = ctl.decks[i];
            let c = DECK[i];
            let x = [0, 60, 120, 180][k];
            let cx = x + 30;
            let beat = k == 1 || k == 2;
            self.rect(x, y, 59, 43, PLATE);
            if ctl.bank == Bank::Edit {
                let p = ctl.pending[i];
                let (kind, name, changed) = if beat {
                    ("BEAT", beat_name(p.beat), p.beat != d.beat)
                } else {
                    ("CH", channel_name(p.channel), p.channel != d.channel)
                };
                self.small(cx, y, &text(format_args!("K{} {kind}", k + 1)), c);
                self.rect(
                    x + 2,
                    y + 13,
                    55,
                    15,
                    if changed { rgb565(rack::DELAY) } else { EDGE },
                );
                self.bold(cx, y + 14, name, if changed { INK } else { WHITE });
                self.small(
                    cx,
                    y + 31,
                    if changed { "PENDING" } else { "ACTIVE" },
                    if changed { rgb565(rack::DELAY) } else { MUTED },
                );
            } else if beat {
                let division = crate::division(d.division).label();
                let name = beat_name(d.beat);
                self.small(cx, y, name, if d.enabled { c } else { MUTED });
                self.dial(cx - 1, y + 21, d.depth);
                let amount = text(format_args!("{division} {}%", d.depth));
                self.small(cx, y + 33, &amount, if d.enabled { WHITE } else { MUTED });
            } else {
                let position = if d.channel == Channel::Filter {
                    d.amount + 50
                } else {
                    d.amount
                };
                self.small(cx, y, channel_name(d.channel), c);
                self.dial(cx - 1, y + 21, position.unsigned_abs());
                let label = match (d.channel, d.amount) {
                    (_, 0) => text(format_args!("DRY")),
                    (Channel::Filter, p) => text(format_args!(
                        "{} {}%",
                        if p < 0 { "LP" } else { "HP" },
                        p.unsigned_abs() * 2
                    )),
                    (_, p) => text(format_args!("{p}%")),
                };
                self.small(cx, y + 33, &label, WHITE);
            }
        }
    }

    pub(super) fn meters(&mut self, y: u16, fx: bool, levels: [[u8; 2]; 2]) -> Area {
        let (first, pitch, h) = if fx { (y + 44, 6, 2) } else { (y + 8, 4, 6) };
        for (i, deck) in levels.into_iter().enumerate() {
            for (channel, level) in deck.into_iter().enumerate() {
                let y = first + if channel == 0 { 0 } else { h + 1 };
                // Use a ceiling so the first segment registers activity.
                let count = (u16::from(level) * 20).div_ceil(255);
                for j in 0..20 {
                    let x = if fx { 0 } else { 6 } + j * pitch;
                    let x = if i == 0 { x } else { 240 - x - (pitch - 1) };
                    let color = match j {
                        0..14 => rack::LIVE,
                        14..18 => rack::HOT,
                        _ => rack::PEAK,
                    };
                    self.rect(
                        x,
                        y,
                        pitch - 1,
                        h,
                        if j < count { rgb565(color) } else { EDGE },
                    );
                }
            }
        }
        Area::new(0, first, 240, 2 * h + 1)
    }
}
