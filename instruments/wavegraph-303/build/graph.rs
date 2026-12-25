//! The contours have two entry points. When the VCA closes, the accent
//! capacitor can keep discharging without running the oscillator or ladder.

extern crate alloc;

use alloc::{format, string::String, vec::Vec};
use wavegraph_compiler::{
    CompileError, Module,
    build::{
        FusionPlan,
        Kernel::{self, Pure, Tick},
    },
};

pub(super) fn plans(source: &str) -> Result<[FusionPlan<'static>; 3], CompileError> {
    let module = Module::parse(source)?;
    // Envelope rates depend only on panel settings and the gate at the
    // event boundary. Each clock still advances once per rendered frame.
    let mut kernels: Vec<(&str, &[&str], Kernel)> = alloc::vec![
        ("EnvelopeRates", &[], Pure("rates")),
        ("FilterEnvelope", &["rates"], Tick("env.decay")),
        ("AmpEnvelope", &["rates"], Tick("env.amplitude")),
        ("Accent", &["envelope", "rates"], Tick("env.accent")),
        (
            "Contours",
            &["filter", "amplitude", "accent"],
            Pure("Contours::new")
        ),
    ];
    let contours = module.plan_region("Tb303Contours", "levels", &kernels)?;

    // Expanding the same subpatch in the voice shares one set of levels
    // between the cutoff and VCA, including on frames without a new cutoff.
    kernels.extend_from_slice(&[
        ("Glide", &[], Tick("glide")),
        ("Cutoff", &["levels"], Tick("cutoff")),
        ("Oscillator", &["increment"], Tick("oscillator")),
        ("FilterDrive", &["audio"], Pure("drive")),
        ("DiodeLadder", &["audio", "cutoff"], Tick("ladder")),
        ("BassMakeup", &["audio"], Pure("makeup")),
        ("HighPass", &["audio"], Tick("coupling")),
        ("Vca", &["audio", "levels"], Pure("vca")),
    ]);
    let voice = module.plan_region("Tb303Voice", "audio", &kernels)?;
    let output = module.plan_region(
        "Tb303Output",
        "audio",
        &[
            ("VoiceFrame", &[], Tick("voice")),
            ("Muffler", &["audio"], Tick("muffler.sample")),
            ("Overdrive", &["audio"], Tick("overdrive.sample")),
            ("Outputs", &["clean", "driven"], Pure("outputs")),
        ],
    )?;
    Ok([contours, voice, output])
}

pub(super) fn compile(source: &str) -> Result<[(&'static str, String); 3], CompileError> {
    let [contours, voice, output] = plans(source)?;
    let contours = contours.emit()?;
    let voice = voice.emit()?;

    // Scope positions are relative to this event span. Keep the frame
    // index local to the oscillator, outside the signal connections.
    let body = voice.body.replace('\n', "\n        ");
    let render = format!(
        "{{
{}    for (frame, sample) in out.iter_mut().enumerate() {{
        let mut oscillator = |inc| vco(inc, frame);
        write(sample, {body});
    }}
}}",
        voice.setup
    );
    let levels = contours.body.replace('\n', "\n    ");
    Ok([
        (
            "contours.rs",
            format!("{{\n{}    {levels}\n}}", contours.setup),
        ),
        ("voice.rs", render),
        ("output.rs", output.emit()?.into_expression()),
    ])
}
