//! An embedding application adds an instrument dependency and one catalog entry.
use core::{convert::Infallible, time::Duration};
use instrument::ui::{Painter, PathElement, PathPainter, Point, Rect, gesture::Gesture};
use std::io;
use wavegraph::catalog::instrument::{self, InstrumentDefinition, Layout, Setting};
use wavegraph::{
    BUILTINS, Editor, Host, InstrumentCatalog, InstrumentId, Note, OutputMode, SavedInstrument,
};

const INVENTORY: &[&InstrumentDefinition] =
    &[&wavegraph_303::INSTRUMENT, &wavegraph_wavetable::INSTRUMENT];
const REORDERED: &[&InstrumentDefinition] =
    &[&wavegraph_wavetable::INSTRUMENT, &wavegraph_303::INSTRUMENT];
const LEAD: &str =
    "node lead wavetable ch=1 track=1 instance=wavetable.1 strip=s1 mix=desk.a steps=60+64";
const BASS: &str =
    "node bass wavetable ch=1 track=2 instance=wavetable.2 strip=s2 mix=desk.b steps=-";
const MIXER: &str = "node s1 strip
node s2 strip
node desk mixer4
connect wavetable.1.out s1.in
connect wavetable.2.out s2.in
connect s1.out desk.a
connect s2.out desk.b
connect wavetable.1.out s1.key
connect wavetable.2.out s2.key
connect wavetable.2.out desk.c
connect wavetable.2.out desk.d
output left s1.out
output right s2.out";

fn save(host: &Host, editor: &mut Editor) -> io::Result<Vec<SavedInstrument>> {
    host.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(3), editor.save_instruments())
            .await
            .map_err(io::Error::other)?
    })
}

// Both pitched test racks sequence the first voice on the left and
// leave the second silent on the right.
fn check_left_output(host: &Host, editor: &Editor) -> io::Result<()> {
    let mut updates = editor.subscribe_playback();
    editor.toggle_transport()?;
    host.runtime()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(3), async {
                while let Some(block) = updates.changed().await {
                    if block.peaks[0] > 0. {
                        assert_eq!(block.peaks[1], 0.);
                        return Ok(());
                    }
                }
                Err(io::Error::other("audio output closed"))
            })
            .await
        })
        .map_err(io::Error::other)?
}

// Record the index marks so the test can compare what each panel actually drew.
#[derive(Default)]
struct Drawing {
    lines: Vec<(Point, Point)>,
}
impl Painter for Drawing {
    type Color = u32;
    type Error = Infallible;
    fn fill_rect(&mut self, _: Rect, _: u32) -> Result<(), Infallible> {
        Ok(())
    }
    fn fill_circle(&mut self, _: Point, _: u16, _: u32) -> Result<(), Infallible> {
        Ok(())
    }
    fn stroke_line(&mut self, a: Point, b: Point, _: u16, _: u32) -> Result<(), Infallible> {
        self.lines.push((a, b));
        Ok(())
    }
}
impl PathPainter for Drawing {
    fn fill_path(&mut self, _: &[PathElement], _: u32) -> Result<(), Infallible> {
        Ok(())
    }
    fn stroke_path(&mut self, _: &[PathElement], _: f32, _: u32) -> Result<(), Infallible> {
        Ok(())
    }
}

#[test]
fn external_faceplate_edits_and_restores_two_independent_voices() -> io::Result<()> {
    let catalog = InstrumentCatalog::new(INVENTORY)?;
    assert!(BUILTINS.find("wavetable").is_none());
    assert_eq!(catalog.definitions()[1].kind, "wavetable");
    let source = format!("{LEAD}\n{BASS}\n{MIXER}");
    let (host, mut editor) =
        Host::start_with_catalog(catalog, &source, 122, OutputMode::Headless, vec![], vec![])?;
    let lead = InstrumentId::parse("wavetable.1").expect("lead ID");
    let bass = InstrumentId::parse("wavetable.2").expect("bass ID");
    let panel = editor.definition(lead).expect("registered").faceplate;
    let first = editor.instrument_binding(lead).expect("lead").voice;
    let second = editor.instrument_binding(bass).expect("bass").voice;
    let initial = editor.playback();
    let state = initial.instrument_controls(first).expect("wavetable");
    let mut before = Drawing::default();
    let Ok(()) = instrument::paint(panel, Layout::Expanded, state, &mut before);
    assert!(!before.lines.is_empty());
    let start = panel
        .hit(Layout::Expanded, Point::new(42, 45))
        .expect("start dial");
    assert_eq!(start.label, "START");
    let (mut drag, press) = start.begin(lead, state, 100.).expect("capture");
    assert_eq!(press.gesture, Gesture::Begin);
    let selected = bass; // Change selection while the lead still owns this drag.
    let change = drag.move_to(70., false).expect("changed");
    let Gesture::Change(value) = change.gesture else {
        unreachable!()
    };
    assert_eq!(drag.end().target.entity, lead);
    editor.set_instrument_parameter(
        change.target.entity,
        Setting {
            id: change.target.parameter,
            value,
        },
    )?;
    let saved = save(&host, &mut editor)?;
    let latest = editor.playback();
    assert_eq!(
        latest
            .instrument_controls(first)
            .and_then(|s| s.value(start.id)),
        Some(70.)
    );
    assert_eq!(
        latest
            .instrument_controls(second)
            .and_then(|s| s.value(start.id)),
        Some(40.)
    );
    let mut after = Drawing::default();
    let Ok(()) = instrument::paint(
        panel,
        Layout::Expanded,
        latest.instrument_controls(first).expect("lead sound"),
        &mut after,
    );
    assert_ne!(before.lines, after.lines);
    assert_eq!(
        editor.instrument_binding(selected).expect("selected").voice,
        second
    );
    assert_ne!(saved[0].sound, saved[1].sound);
    assert!(
        editor
            .set_instrument_parameter(
                lead,
                Setting {
                    id: start.id,
                    value: 999.
                }
            )
            .is_err()
    );
    editor.set_step(
        first,
        0,
        &[
            Note {
                number: 60,
                velocity: 90,
            },
            Note {
                number: 67,
                velocity: 96,
            },
        ],
    )?;
    check_left_output(&host, &editor)?;
    host.shutdown()?;

    let catalog = InstrumentCatalog::new(REORDERED)?;
    let source = format!("{BASS}\n{LEAD}\n{MIXER}");
    assert_eq!(saved[0].instance, "wavetable.1");
    assert_eq!(saved[1].instance, "wavetable.2");
    // Import a saved sound in the original spelling, then save both canonically.
    let mut imported = saved.clone();
    imported[0].instance = "wavetable_1".into();
    let (host, mut reopened) = Host::start_with_catalog(
        catalog,
        &source,
        122,
        OutputMode::Headless,
        vec![],
        imported,
    )?;
    assert_ne!(
        first,
        reopened.instrument_binding(lead).expect("rebound").voice
    );
    assert_eq!(save(&host, &mut reopened)?, saved);
    host.shutdown()
}
#[test]
fn built_in_controls_round_trip_at_native_precision() -> io::Result<()> {
    let (host, mut editor) =
        Host::start_with_editor(wavegraph::RACK_3389, 122, OutputMode::Headless)?;
    let bass = InstrumentId::parse("tb303.1").expect("bass ID");
    let drum = InstrumentId::parse("tr909.1").expect("kit ID");
    let cutoff = wavegraph_303::Message::CutoffHz(315.125)
        .catalog_setting()
        .expect("cutoff");
    let kick = wavegraph_909::Setting::KickTuneHz(52.125).catalog_setting();
    editor.set_instrument_parameter(bass, cutoff)?;
    editor.set_instrument_parameter(drum, kick)?;
    let saved = save(&host, &mut editor)?;
    host.shutdown()?;
    let (host, editor) = Host::start_with_catalog(
        BUILTINS,
        wavegraph::RACK_3389,
        122,
        OutputMode::Headless,
        vec![],
        saved,
    )?;
    let playback = editor.playback();
    for (id, setting) in [(bass, cutoff), (drum, kick)] {
        let voice = editor.instrument_binding(id).expect("bound").voice;
        let sound = playback.instrument_controls(voice).expect("snapshot");
        assert_eq!(sound.value(setting.id), Some(setting.value));
        let definition = editor.definition(id).expect("definition");
        assert!(
            definition
                .parameters
                .iter()
                .all(|p| sound.value(p.id).is_some())
        );
        assert!(definition.parameters.iter().any(|p| p.id == setting.id));
    }
    host.shutdown()
}

#[test]
fn bad_registration_and_damaged_saved_sounds_fail_before_playback() -> io::Result<()> {
    const DUPLICATES: &[&InstrumentDefinition] = &[
        &wavegraph_wavetable::INSTRUMENT,
        &wavegraph_wavetable::INSTRUMENT,
    ];
    assert!(InstrumentCatalog::new(DUPLICATES).is_err());
    let catalog = InstrumentCatalog::new(INVENTORY)?;
    let source = format!("{LEAD}\n{BASS}\n{MIXER}");
    for (saved, expected) in [
        vec![SavedInstrument {
            instance: "wavetable.1".into(),
            sound: vec![255],
        }],
        vec![SavedInstrument {
            instance: "wavetable.3".into(),
            sound: vec![1],
        }],
        vec![
            SavedInstrument {
                instance: "wavetable_1".into(),
                sound: vec![1],
            },
            SavedInstrument {
                instance: "wavetable.1".into(),
                sound: vec![1],
            },
        ],
    ]
    .into_iter()
    .zip([
        "unsupported sound version",
        "unknown saved instrument",
        "duplicate saved instrument",
    ]) {
        let error =
            Host::start_with_catalog(catalog, &source, 122, OutputMode::Headless, vec![], saved)
                .expect_err("invalid project");
        assert!(error.to_string().contains(expected), "{error}");
    }
    Ok(())
}

#[test]
fn factory_rack_keeps_the_legacy_signal_program_and_outputs() -> io::Result<()> {
    use wavegraph::{RACK_3389, compile};

    // Recreate the old declarations and alias wiring, including the kick sidechains.
    let mut legacy = RACK_3389.to_owned();
    for (id, alias) in [
        ("tb303.1", "acid"),
        ("tb303.2", "harmony"),
        ("tr808.1", "drums808"),
        ("tr909.1", "drums909"),
    ] {
        let prefix = format!("{id}.");
        assert!(legacy.contains(&prefix));
        legacy = legacy
            .replace(&prefix, &format!("{alias}."))
            .replace(id, &id.replace('.', "_"));
    }
    assert_eq!(compile(RACK_3389)?, compile(&legacy)?);
    Ok(())
}

#[test]
fn guitar_presets_and_edits_address_one_instance_on_a_shared_channel() -> io::Result<()> {
    use wavegraph_guitar::{INSTRUMENT, parameter::DEPTH};
    const GUITARS: &[&InstrumentDefinition] = &[&INSTRUMENT];
    let catalog = InstrumentCatalog::new(GUITARS)?;
    let source = format!("{LEAD}\n{BASS}\n{MIXER}").replace("wavetable", "guitar");
    let (host, mut editor) =
        Host::start_with_catalog(catalog, &source, 126, OutputMode::Headless, vec![], vec![])?;
    let a = InstrumentId::parse("guitar.1").expect("first guitar");
    let b = InstrumentId::parse("guitar.2").expect("second guitar");
    let first = editor.instrument_binding(a).expect("lead").voice;
    let second = editor.instrument_binding(b).expect("response").voice;
    assert_eq!((INSTRUMENT.preset)(0), Some("9PM"));
    assert_eq!((INSTRUMENT.preset)(1), Some("Nylon"));
    assert_eq!((INSTRUMENT.preset)(2), Some("HOOKY"));
    assert_eq!((INSTRUMENT.preset)(3), None);
    editor.recall_instrument_preset(b, 2)?;
    editor.set_instrument_parameter(
        a,
        Setting {
            id: DEPTH,
            value: -3.,
        },
    )?;
    let saved = save(&host, &mut editor)?;
    assert_ne!(saved[0].sound, saved[1].sound);
    let now = editor.playback();
    assert_eq!(
        now.instrument_controls(second)
            .and_then(|s| s.value(wavegraph_guitar::parameter::TONE)),
        Some(2.)
    );
    assert_eq!(
        now.instrument_controls(first).and_then(|s| s.value(DEPTH)),
        Some(-3.)
    );
    assert_eq!(
        now.instrument_controls(second).and_then(|s| s.value(DEPTH)),
        Some(0.)
    );
    editor.recall_instrument_preset(a, 0)?;
    save(&host, &mut editor)?;
    assert_eq!(
        editor
            .playback()
            .instrument_controls(first)
            .and_then(|s| s.value(DEPTH)),
        Some(0.)
    );
    check_left_output(&host, &editor)?;
    host.shutdown()
}
