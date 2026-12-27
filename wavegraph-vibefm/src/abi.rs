//! Only this adapter borrows SDK buffers and enters the two serialized flows.
use crate::{
    controls::{Controls, Event, Page},
    instrument::Instrument,
    link::{Meters, Reader, Settings, Snapshots, Writer},
    output::Port,
    panel::Display,
    rack::Rack,
    scope::{Capture, FLAT, Published, Trace},
};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use vibefm::{
    AudioBlock, AudioOut, Button, ControlHost, Encoder, Framebuffer, InPlace, NoteMode, Transport,
};
use wavegraph_core::sample::FromSample;

struct ControlFlow {
    controls: Controls,
    writer: Writer<'static>,
    display: Display,
    trace: Trace,
    splash_frames: u8,
}

// The SDK's MIDI queue has one producer. After initialization the audio
// callback owns MIDI, pitch, and gate, including front-panel notes.
impl Port for AudioOut {
    fn midi(&mut self, frame: usize, bytes: [u8; 3]) -> bool {
        self.send_at(frame, bytes)
    }

    fn pitch(&mut self, volts: f32) {
        self.set_cv(volts);
    }

    fn gate(&mut self, high: bool) {
        self.set_gate(high);
    }
}

struct AudioFlow {
    rack: Rack<'static, AudioOut>,
    reader: Reader<'static>,
    last: Settings,
    scope: Capture,
    cue: Option<crate::splash::Cue>,
    channel: usize,
}
static INTRO: AtomicBool = AtomicBool::new(false);
static mut SNAPSHOTS: Option<Snapshots> = None;
static mut TUNING: Option<wavegraph_core::Tuning> = None;
static mut RETURNS: crate::rack::effects::Memory = crate::rack::effects::Memory::EMPTY;
static SCOPES: [Published; 4] = [const { Published::new() }; 4];
static SCOPE_CHANNEL: AtomicU32 = AtomicU32::new(0);
static STOPPED: AtomicU32 = AtomicU32::new(0);
static APPLIED: AtomicU32 = AtomicU32::new(0);
static METERS: Meters = Meters::new();
static QUIET: Meters = Meters::new();
// Clip automation is seven-bit. A free parameter retains its native Program value.
static SOUND: [[AtomicU32; 3]; 4] = [const { [const { AtomicU32::new(0) }; 3] }; 4];
fn publish_sound(channel: usize, values: [u8; 10]) {
    for (word, chunk) in SOUND[channel].iter().zip(values.chunks(4)) {
        let mut bytes = [0; 4];
        bytes[..chunk.len()].copy_from_slice(chunk);
        word.store(u32::from_le_bytes(bytes), Relaxed);
    }
}
fn sounding() -> [[u8; 10]; 4] {
    core::array::from_fn(|ch| {
        let mut out = [0; 10];
        for (chunk, word) in out.chunks_mut(4).zip(&SOUND[ch]) {
            chunk.copy_from_slice(&word.load(Relaxed).to_le_bytes()[..chunk.len()]);
        }
        out
    })
}
impl ControlFlow {
    fn sync_automation(&mut self) {
        // A second detent before the next audio block must start from the
        // previous manual edit, even while the old CC is still published.
        if APPLIED.load(core::sync::atomic::Ordering::Acquire) == self.controls.settings.revision {
            self.controls.automation = sounding();
        }
        if STOPPED.load(core::sync::atomic::Ordering::Acquire) != self.controls.settings.panic {
            self.controls.automation = [[u8::MAX; 10]; 4];
        }
    }
    fn event(&mut self, host: &mut impl ControlHost, event: &Event) {
        self.sync_automation();
        self.controls.sdk_event(host, event, &METERS);
        if self.controls.take_save_request() {
            let saved = crate::save::save(host, &self.controls);
            self.controls
                .patterns
                .notice(if saved { "SAVED" } else { "SAVE FAILED" });
            self.controls.edit_revision = self.controls.edit_revision.wrapping_add(1);
        }
        self.controls.settings.revision = self.controls.settings.revision.wrapping_add(1);
        self.writer.publish(&self.controls);
    }
    fn rings(&self, host: &mut impl ControlHost, sounding: &[[u8; 10]; 4]) {
        let c = &self.controls;
        let ch = c.channel;
        let mut rings = [None; 7];
        rings[4] = Some(f32::from(u8::try_from(ch).expect("channel")) / 3.);
        rings[6] = Some(f32::from(c.patterns.slot(ch)) / 15.);
        match c.page {
            Page::Sound if c.instrument(ch) == Instrument::Supersaw => {
                let last = crate::supersaw::Patch::last_preset();
                rings[5] = Some(f32::from(c.saw_preset[ch]) / f32::from(last));
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    let (pos, max) = c.settings.supersaw[ch].position(c.saw_page[ch], i);
                    *ring = Some(f32::from(pos) / f32::from(max));
                }
            }
            Page::Sound if c.instrument(ch) == Instrument::Guitar => {
                let page = c.guitar_page[ch];
                rings[5] =
                    Some(f32::from(c.guitar_preset[ch]) / f32::from(crate::guitar::last_preset()));
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    let (position, max) = page.position(c.settings.guitar[ch], i);
                    *ring = Some(f32::from(position) / f32::from(max));
                }
            }
            Page::Sound if c.instrument(ch) == Instrument::Hoover => {
                let page = c.hoover_page[ch];
                let last = u8::try_from(wavegraph_hoover::Patch::PRESETS.len().saturating_sub(1))
                    .expect("Hoover presets");
                rings[5] = Some(f32::from(c.hoover_preset[ch]) / f32::from(last));
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    let (position, max) = page.position(c.settings.hoover[ch], i);
                    *ring = Some(f32::from(position) / f32::from(max));
                }
            }
            Page::Sound if c.instrument(ch).is_synth() => {
                let patch = c.synth_patch(ch);
                let page = c.synth_page[ch];
                let (value, max) = patch.selector(page);
                rings[5] = Some(f32::from(value) / f32::from(max));
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    *ring = Some(
                        patch
                            .position(page, i)
                            .map_or(0., |(v, max)| f32::from(v) / f32::from(max)),
                    );
                }
            }
            Page::Sound if c.instrument(ch) == Instrument::Tb303 => {
                rings[5] = Some(f32::from(c.settings.bass[ch].preset) / 6.);
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    *ring = wavegraph_303::ui::touch::parameter(c.row[ch], i).map(|p| {
                        let automated = sounding[ch][p as usize];
                        let value = if automated <= 127 {
                            automated
                        } else {
                            c.settings.bass[ch].program.midi_value(p)
                        };
                        f32::from(value) / 127.
                    });
                }
            }
            Page::Sound => {
                let kit = &c.settings.kits[ch];
                rings[5] = Some(f32::from(u8::try_from(kit.voice).expect("voice")) / 5.);
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    let (v, max) = kit.knob(i);
                    *ring = Some(f32::from(v) / f32::from(max));
                }
            }
            Page::Perform(bank) => {
                let strip = c.settings.performance.get(ch, bank);
                rings[5] = Some(f32::from(bank as u8) / 9.);
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    let max = bank.limits()[i];
                    *ring = Some(
                        if max == 0
                            || (bank == crate::performance::Bank::Arp
                                && !c.instrument(ch).is_melodic())
                        {
                            0.
                        } else {
                            f32::from(strip.values[i]) / f32::from(max)
                        },
                    );
                }
            }
            Page::Contours => {
                rings[5] = Some(0.);
                for (i, p) in crate::panel::performance::CONTOUR.into_iter().enumerate() {
                    let v = sounding[ch][p as usize];
                    let level = if v <= 127 {
                        v
                    } else {
                        c.settings.bass[ch].program.midi_value(p)
                    };
                    rings[i] = Some(f32::from(level) / 127.);
                }
            }
            Page::Mix => {
                for (i, ring) in rings[..4].iter_mut().enumerate() {
                    *ring = Some(f32::from(c.settings.levels[i]) / 127.);
                }
            }
            Page::Seq => {
                for (ring, v) in rings[..3].iter_mut().zip(c.patterns.rings(ch)) {
                    *ring = Some(v);
                }
                rings[5] = Some(if c.instrument(ch).is_melodic() {
                    f32::from(c.patterns.pitch(ch)) / 127.
                } else {
                    f32::from(u8::try_from(c.patterns.voice(ch)).expect("voice")) / 5.
                });
                if c.shift {
                    rings[0] = None;
                    rings[2] = Some(
                        f32::from(c.patterns.length(ch)) / (16. * f32::from(c.patterns.bars(ch))),
                    );
                    if c.instrument(ch).is_melodic() {
                        rings[1] = c
                            .patterns
                            .cell(ch, c.patterns.cursor(ch), 0)
                            .map(|cell| f32::from(cell.gate) / 8.);
                    }
                    rings[3] = Some(f32::from(c.patterns.shuffle.amount()) / 100.);
                } else {
                    rings[3] = Some((f32::from(c.settings.transport.bpm) - 30.) / 270.);
                }
            }
            Page::Help => {}
        }
        if let Some(picker) = c.picker {
            let position = Instrument::ALL
                .iter()
                .position(|&i| i == picker.choice)
                .expect("picker choice");
            let last =
                u8::try_from(Instrument::ALL.len().saturating_sub(1)).expect("catalog length");
            let level = f32::from(u8::try_from(position).expect("catalog index")) / f32::from(last);
            rings.fill(Some(0.));
            rings[4] = Some(level);
            rings[6] = Some(level);
        }
        for (i, value) in (0..7).zip(rings) {
            if let Some(v) = value {
                host.set_encoder(Encoder(i), v, false);
            }
        }
    }

    fn lights(&self, host: &mut impl ControlHost, meters: &Meters) {
        let c = &self.controls;
        let head = meters.record_step(
            c.channel,
            c.settings.transport,
            c.patterns.slot(c.channel),
            c.patterns.assignments()[c.channel],
        );
        for pad in 0..16 {
            let (rgb, level) = c.pad_light(pad, head.map(|(step, _)| step));
            host.set_pad(pad, rgb, level);
        }
        host.set_button(
            Button::REC,
            wavegraph_ui::palette::rack::PEAK,
            f32::from(u8::from(c.patterns.recording)),
        );
    }
}

struct InstrumentRack;

vibefm::firmware!(in_place InstrumentRack);

impl InPlace for InstrumentRack {
    type Control = ControlFlow;
    type Audio = AudioFlow;
    const NOTES: NoteMode = NoteMode::Notes {
        pads: true,
        own_octave: false,
    };

    unsafe fn start(
        rate: f32,
        host: &mut impl ControlHost,
        control: &mut Option<ControlFlow>,
        audio: &mut Option<AudioFlow>,
    ) {
        // Drop both endpoints and the voices borrowing TUNING before
        // reusing either static. Keep the old writer for pending note-offs.
        *control = None;
        let previous = audio.take().map(|a| a.rack.output);
        // SAFETY: the SDK has stopped both flows, and the previous owners
        // of the snapshots and tuning table are gone.
        let storage = &raw mut SNAPSHOTS;
        let tuning = &raw mut TUNING;
        let (writer, reader) = unsafe { exchange(&mut *storage) };
        let mut output = previous.unwrap_or_else(|| {
            // SAFETY: only the first startup claims a writer. Subsequent
            // initializations transfer it with the previous output state.
            crate::output::Output::new(unsafe { AudioOut::claim() })
        });
        output.reset();
        // SAFETY: both flows are stopped. Taking the previous audio state
        // released its unique borrows of the tuning and effect buffers.
        let returns = &raw mut RETURNS;
        unsafe { start_audio(audio, rate, output, reader, &mut *tuning, &mut *returns) };
        start_controls(control, writer);
        INTRO.store(true, Relaxed);
        if let Some(c) = control.as_mut()
            && let Some(ok) = crate::save::load(host, &mut c.controls)
        {
            c.controls
                .patterns
                .notice(if ok { "LOADED" } else { "BAD SAVE" });
            c.writer.publish(&c.controls);
        }
        for (ch, scope) in SCOPES.iter().enumerate() {
            publish_sound(ch, [u8::MAX; 10]);
            scope.publish(&FLAT);
        }
        SCOPE_CHANNEL.store(0, Relaxed);
        STOPPED.store(0, Relaxed);
        APPLIED.store(0, Relaxed);
        METERS.clear();
        if let Some(c) = control.as_ref() {
            for (i, label) in (0..6).zip(c.controls.labels()) {
                host.label(Button(i), label);
            }
        }
    }

    fn on_event(c: &mut ControlFlow, host: &mut impl ControlHost, event: Event) {
        // A tap dismisses the glass without turning a hidden knob.
        // Preserve the first actual key, encoder, or transport command.
        if event.kind == 16 && event.id == 0 && INTRO.swap(false, Relaxed) {
            return;
        }
        if matches!(event.kind, 3 | 4 | 5 | 9 | 18)
            || (event.kind == 8 && event.id == 0 && event.down != 0)
        {
            INTRO.store(false, Relaxed);
        }
        let old = c.controls.channel;
        let labels = c.controls.labels();
        let old_instrument = c.controls.instrument(old);
        c.event(host, &event);
        if old != c.controls.channel || old_instrument != c.controls.instrument(old) {
            SCOPE_CHANNEL.store(
                u32::try_from(c.controls.channel).expect("rack channel"),
                Relaxed,
            );
            c.trace = FLAT;
        }
        for (i, label) in c.controls.labels().into_iter().enumerate() {
            if label != labels[i] {
                host.label(Button(u8::try_from(i).expect("softkey")), label);
            }
        }
    }

    fn on_draw(c: &mut ControlFlow, host: &mut impl ControlHost, mut frame: Framebuffer<'_>) {
        let pixels = frame.pixels_mut();
        if INTRO.load(Relaxed) {
            // Audio normally closes the title. A paused audio host must
            // still make progress and expose the panel on its own.
            if c.splash_frames < 90 {
                if c.splash_frames == 0 {
                    crate::splash::paint(pixels);
                }
                c.splash_frames = c.splash_frames.saturating_add(1);
                return;
            }
            INTRO.store(false, Relaxed);
        }
        let stopped = STOPPED.load(core::sync::atomic::Ordering::Acquire);
        let waiting_for_stop = stopped != c.controls.settings.panic;
        c.sync_automation();
        let values = c.controls.automation;
        c.rings(host, &values);
        if waiting_for_stop {
            c.trace = FLAT;
        } else if let Some(scope) = SCOPES.get(c.controls.channel) {
            scope.read_into(&mut c.trace);
        }
        let meters = if waiting_for_stop { &QUIET } else { &METERS };
        c.lights(host, meters);
        c.display
            .draw(pixels, &mut c.controls, meters, &c.trace, values);
    }

    fn render(a: &mut AudioFlow, block: AudioBlock<'_>, position: Option<Transport>) {
        a.rack.output.port.begin_block(&block);
        let AudioBlock { left, right, .. } = block;
        let old = a.reader.assignments()[a.channel];
        if let Some(settings) = a.reader.receive(&mut a.rack) {
            if settings.panic != a.last.panic {
                a.scope.reset();
                for scope in &SCOPES {
                    scope.publish(&FLAT);
                }
                METERS.take_peaks();
            }
            settings.apply(&a.last, &mut a.rack);
            a.last = *settings;
        }
        if position.as_ref().is_some_and(|p| p.playing) || a.last.transport.playing() {
            INTRO.store(false, Relaxed);
        }
        a.rack.sequence.follow(position);
        let channel = usize::try_from(SCOPE_CHANNEL.load(Relaxed)).expect("rack channel");
        if channel != a.channel || old != a.reader.assignments()[channel] {
            a.scope.reset();
            if let Some(scope) = SCOPES.get(channel) {
                scope.publish(&FLAT);
            }
            a.channel = channel;
        }
        let peaks = a
            .rack
            .render_stereo_with_tap(left, right, channel, |samples| {
                if let Some(scope) = SCOPES.get(channel) {
                    a.scope
                        .push(samples.iter().copied().map(f32::from_sample), scope);
                }
            });
        if let Some(cue) = &mut a.cue
            && cue.mix(left, right, !INTRO.load(Relaxed))
        {
            a.cue = None;
            INTRO.store(false, Relaxed);
        }
        METERS.publish(&a.rack, peaks, a.reader.assignments());
        for ch in 0..4 {
            publish_sound(ch, a.rack.automation(ch));
        }
        STOPPED.store(a.last.panic, core::sync::atomic::Ordering::Release);
        APPLIED.store(a.last.revision, core::sync::atomic::Ordering::Release);
    }
}

// Keep the rack, exchange slots, control banks, and save decoder in separate
// stack frames so their temporary buffers can reuse the same Wasm stack.
#[inline(never)]
fn exchange(storage: &'static mut Option<Snapshots>) -> (Writer<'static>, Reader<'static>) {
    storage.get_or_insert_with(Snapshots::new).split()
}

#[inline(never)]
fn start_audio(
    audio: &mut Option<AudioFlow>,
    rate: f32,
    output: crate::output::Output<AudioOut>,
    reader: Reader<'static>,
    tuning: &'static mut Option<wavegraph_core::Tuning>,
    returns: &'static mut crate::rack::effects::Memory,
) {
    let mut rack = Rack::with_output(rate, output, tuning);
    rack.attach_effects(returns);
    *audio = Some(AudioFlow {
        rack,
        reader,
        last: Settings::new(),
        scope: Capture::new(rate),
        cue: Some(crate::splash::Cue::new(Rack::<AudioOut>::host_rate(rate).1)),
        channel: 0,
    });
}

#[inline(never)]
fn start_controls(control: &mut Option<ControlFlow>, writer: Writer<'static>) {
    *control = Some(ControlFlow {
        controls: Controls::new(),
        writer,
        display: Display::new(),
        trace: FLAT,
        splash_frames: 0,
    });
}
