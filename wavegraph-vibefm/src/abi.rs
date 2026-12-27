//! Only this adapter borrows SDK buffers and enters the two serialized flows.
use crate::{
    controls::{Controls, Event, Page},
    instrument::Instrument,
    link::{Meters, Reader, Settings, Snapshots, Writer},
    output::Port,
    panel::{self, Display},
    rack::Rack,
    scope::{Capture, FLAT, Published, Trace},
};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use wavegraph_core::sample::FromSample;

unsafe extern "C" {
    fn vibe_notes(flags: i32);
    fn vibe_cv_out(volts: f32);
    fn vibe_gate_out(on: i32);
    fn vibe_midi_send_at(status: u8, key: u8, value: u8, frame: i32) -> i32;
    fn vibe_led_ring(encoder: i32, value: f32, bipolar: i32);
    fn vibe_led_pad(pad: i32, rgb: u32, level: f32);
    fn vibe_led_button(button: i32, rgb: u32, level: f32);
    fn vibe_label(button: i32, text: *const core::ffi::c_char);
}

struct ControlFlow {
    controls: Controls,
    writer: Writer<'static>,
    display: Display,
    trace: Trace,
}

// The SDK's MIDI queue has one producer. After initialization the audio
// callback owns MIDI, pitch, and gate, including front-panel notes.
struct SdkPort;
impl Port for SdkPort {
    fn midi(&mut self, frame: usize, [status, key, value]: [u8; 3]) -> bool {
        let frame = i32::try_from(frame).expect("bounded VIBE audio block");
        // SAFETY: scalar arguments, called on the sole writer.
        unsafe { vibe_midi_send_at(status, key, value, frame) == 0 }
    }
    fn pitch(&mut self, volts: f32) {
        // SAFETY: scalar SDK setter on the sole writer.
        unsafe { vibe_cv_out(volts) }
    }
    fn gate(&mut self, high: bool) {
        // SAFETY: scalar SDK setter on the sole writer.
        unsafe { vibe_gate_out(i32::from(high)) }
    }
}
struct AudioFlow {
    rack: Rack<'static, SdkPort>,
    reader: Reader<'static>,
    last: Settings,
    scope: Capture,
    channel: usize,
}
static mut SNAPSHOTS: Option<Snapshots> = None;
static mut TUNING: Option<wavegraph_core::Tuning> = None;
static mut CONTROL: Option<ControlFlow> = None;
static mut AUDIO: Option<AudioFlow> = None;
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
    fn event(&mut self, event: &Event) {
        self.sync_automation();
        self.controls.event_at(event, &METERS);
        if self.controls.take_save_request() {
            let saved = crate::save::save(&self.controls);
            self.controls
                .patterns
                .notice(if saved { "SAVED" } else { "SAVE FAILED" });
            self.controls.edit_revision = self.controls.edit_revision.wrapping_add(1);
        }
        self.controls.settings.revision = self.controls.settings.revision.wrapping_add(1);
        self.writer.publish(&self.controls);
    }
    fn rings(&self, sounding: &[[u8; 10]; 4]) {
        let c = &self.controls;
        let ch = c.channel;
        let mut rings = [None; 7];
        rings[4] = Some(f32::from(u8::try_from(ch).expect("channel")) / 3.);
        rings[6] = Some(f32::from(c.patterns.slot(ch)) / 15.);
        match c.page {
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
                // SAFETY: display flow publishes scalar encoder positions.
                unsafe {
                    vibe_led_ring(i, v, 0);
                }
            }
        }
    }

    fn lights(&self, meters: &Meters) {
        let c = &self.controls;
        let head = meters.record_step(
            c.channel,
            c.settings.transport,
            c.patterns.slot(c.channel),
            c.patterns.assignments()[c.channel],
        );
        for pad in 0..16 {
            let (rgb, level) = c.pad_light(pad, head.map(|(step, _)| step));
            // SAFETY: the control flow owns the SDK's display and lights.
            unsafe { vibe_led_pad(i32::from(pad), rgb, level) }
        }
        // SAFETY: VB_REC is button 21 in the pinned SDK.
        unsafe {
            vibe_led_button(
                21,
                wavegraph_ui::palette::rack::PEAK,
                f32::from(u8::from(c.patterns.recording)),
            )
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn vibe_on_flows() -> i32 {
    2
}

#[unsafe(no_mangle)]
extern "C" fn vibe_on_init(rate: f32) {
    // SAFETY: the SDK stops both flows before initialization. Drop the old
    // endpoints before replacing their backing storage. Taking AUDIO drops
    // all voices borrowing TUNING before start_audio replaces the table.
    // Afterwards only the audio flow reads the shared tuning table.
    unsafe {
        CONTROL = None;
        let audio = &raw mut AUDIO;
        let control = &raw mut CONTROL;
        let previous = (*audio).take().map(|a| a.rack.output);
        let storage = &raw mut SNAPSHOTS;
        let tuning = &raw mut TUNING;
        let (writer, reader) = exchange(&mut *storage);
        start_audio(&mut *audio, rate, previous, reader, &mut *tuning);
        start_controls(&mut *control, writer);
        if let Some(c) = (*control).as_mut()
            && let Some(ok) = crate::save::load(&mut c.controls)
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
        vibe_notes(1 | 4); // SDK notes and pad notes
        if let Some(c) = (*control).as_ref() {
            for (i, label) in (0..6).zip(c.controls.labels()) {
                vibe_label(i, label.as_ptr());
            }
        }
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
    previous: Option<crate::output::Output<SdkPort>>,
    reader: Reader<'static>,
    tuning: &'static mut Option<wavegraph_core::Tuning>,
) {
    let mut rack = Rack::with_tuning(rate, SdkPort, tuning);
    if let Some(output) = previous {
        rack.output = output;
    }
    rack.output.reset();
    *audio = Some(AudioFlow {
        rack,
        reader,
        last: Settings::new(),
        scope: Capture::new(rate),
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
    });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn vibe_on_event(event: *const Event) {
    // SAFETY: events and draw are serialized by the SDK and this event is live.
    unsafe {
        let control = &raw mut CONTROL;
        if let (Some(c), Some(ev)) = ((*control).as_mut(), event.as_ref()) {
            let old = c.controls.channel;
            let labels = c.controls.labels();
            let old_instrument = c.controls.instrument(old);
            c.event(ev);
            if old != c.controls.channel || old_instrument != c.controls.instrument(old) {
                SCOPE_CHANNEL.store(
                    u32::try_from(c.controls.channel).expect("rack channel"),
                    Relaxed,
                );
                c.trace = FLAT;
            }
            for (i, label) in c.controls.labels().into_iter().enumerate() {
                if label != labels[i] {
                    vibe_label(i32::try_from(i).expect("softkey"), label.as_ptr());
                }
            }
        }
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn vibe_on_draw(buffer: *mut u16) {
    // SAFETY: the SDK gives the display flow exclusive access to its entire
    // row-major 480 x 320 framebuffer until this callback returns.
    unsafe {
        let control = &raw mut CONTROL;
        if let (Some(c), Some(pixels)) = (
            (*control).as_mut(),
            buffer.cast::<[u16; panel::PIXELS]>().as_mut(),
        ) {
            let waiting_for_stop =
                STOPPED.load(core::sync::atomic::Ordering::Acquire) != c.controls.settings.panic;
            c.sync_automation();
            let values = c.controls.automation;
            c.rings(&values);
            if waiting_for_stop {
                c.trace = FLAT;
            } else if let Some(scope) = SCOPES.get(c.controls.channel) {
                scope.read_into(&mut c.trace);
            }
            let meters = if waiting_for_stop { &QUIET } else { &METERS };
            c.lights(meters);
            c.display
                .draw(pixels, &mut c.controls, meters, &c.trace, values);
        }
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn vibe_on_audio(
    _input: *const f32,
    left: *mut f32,
    right: *mut f32,
    frames: i32,
) {
    let Ok(n @ 1..=256) = usize::try_from(frames) else {
        return;
    };
    if left.is_null() || right.is_null() {
        return;
    }
    // SAFETY: the SDK's stereo outputs are distinct, aligned arrays, borrowed
    // exclusively here. Only the audio flow accesses the graph and reader.
    unsafe {
        let left = core::slice::from_raw_parts_mut(left, n);
        let right = core::slice::from_raw_parts_mut(right, n);
        let audio = &raw mut AUDIO;
        if let Some(a) = (*audio).as_mut() {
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
            METERS.publish(&a.rack, peaks, a.reader.assignments());
            for ch in 0..4 {
                publish_sound(ch, a.rack.automation(ch));
            }
            STOPPED.store(a.last.panic, core::sync::atomic::Ordering::Release);
            APPLIED.store(a.last.revision, core::sync::atomic::Ordering::Release);
        } else {
            left.fill(0.);
            right.fill(0.);
        }
    }
}
