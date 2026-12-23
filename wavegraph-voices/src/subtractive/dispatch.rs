use wavegraph_core::midi::Note;
use wavegraph_voices::{
    Adsr, FilterEnvelopeSource, PwmRate, SubtractiveMessage as Message, SubtractiveVoice, Waveform,
};

// The public protocol is non-exhaustive. Forward any future control to
// the native voice until the patch declares an inlet for it.
pub(super) fn apply(synth: &mut SubtractiveVoice<'_>, message: Message) {
    match message {
        Message::NoteOn {
            note: number,
            velocity,
        } => route_on(synth, Note { number, velocity }),
        Message::NoteOff(note) => route_off(synth, note),
        Message::Waveform(w) => route_waveform(synth, w),
        Message::OscillatorShape(percent) => route_shape(synth, percent),
        Message::PwmRate(rate) => route_pwm(synth, rate),
        Message::CutoffHz(hz) => route_cutoff(synth, hz),
        Message::VcaEnvelope(adsr) => route_amp(synth, adsr),
        Message::FilterEnvelope(adsr) => route_filter(synth, adsr),
        Message::FilterEnvelopeSource(src) => route_source(synth, src),
        Message::FilterEnvelopeDepth(percent) => route_depth(synth, percent),
        other => synth.apply(other),
    }
}
