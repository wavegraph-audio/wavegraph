//! Resolve a rack's musical assignments before binding its DSP nodes.

use crate::{InstrumentId, TrackId};
use alloc::{format, vec::Vec};
use std::io;
use wavegraph_compiler::{Endpoint, Node};

/// A musical track's current rack assignment, resolved for one compiled graph.
/// Persist the track and instrument IDs. Look up the node indices again when
/// binding a new graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackBinding {
    /// Project-local identity of the musical track.
    pub id: TrackId,
    /// Project-local instrument instance, independent of the voice's WGL alias.
    pub instrument: InstrumentId<&'static str>,
    /// DSP node that receives the track's instrument events.
    pub voice: u8,
    /// Strip that receives the track's insert automation.
    pub strip: u8,
    /// Mixer containing this track's fader and sends.
    pub mixer: u8,
    /// Zero-based input on the mixer.
    pub input: u8,
}

const TRACK_KEYS: [&str; 3] = ["track", "strip", "mix"];

fn binding(
    catalog: crate::InstrumentCatalog,
    nodes: &[Node],
    voice: usize,
) -> Result<TrackBinding, String> {
    let node = &nodes[voice];
    let option = |name: &str| {
        node.options
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, text)| text.as_str())
            .ok_or_else(|| format!("missing '{name}' in track binding"))
    };
    let (scope, _) = node.scoped_alias();
    let endpoint = |target: &str, kinds: &[&str]| {
        nodes
            .iter()
            .position(|n| {
                let (parent, alias) = n.scoped_alias();
                parent == scope
                    && (alias == target || n.instance() == Some(target))
                    && kinds.contains(&n.kind.as_str())
            })
            .and_then(|i| u8::try_from(i).ok())
            .ok_or_else(|| {
                format!(
                    "invalid track endpoint '{target}' (expected {})",
                    kinds.join(" or ")
                )
            })
    };
    let track = option("track")?;
    let id = track
        .parse::<u32>()
        .ok()
        .and_then(TrackId::new)
        .ok_or_else(|| format!("invalid track number '{track}'"))?;
    let text = option("instance")?;
    let instance = InstrumentId::parse(text)
        .filter(|id| id.kind == node.kind)
        .ok_or_else(|| format!("expected a '{}' instance ID, found '{text}'", node.kind))?;
    let kind = catalog
        .find(instance.kind)
        .map(|d| d.kind)
        .ok_or_else(|| format!("unsupported track instrument '{}'", instance.kind))?;
    let mix = option("mix")?;
    let Endpoint { target, port } =
        Endpoint::parse(mix).ok_or_else(|| format!("expected mixer.input, found '{mix}'"))?;
    let input = crate::effects::MIXER_INPUTS
        .iter()
        .position(|&p| p == port)
        .and_then(|i| u8::try_from(i).ok())
        .ok_or_else(|| format!("invalid mixer input '{mix}'"))?;
    Ok(TrackBinding {
        id,
        instrument: InstrumentId::new(kind, instance.number()).expect("parsed nonzero instance"),
        voice: u8::try_from(voice).map_err(|e| e.to_string())?,
        strip: endpoint(option("strip")?, &["strip", "strip4"])?,
        mixer: endpoint(target, &["mixer4"])?,
        input,
    })
}

/// Consume the track options. Keep each instance ID until its native node is
/// bound, including nodes that have no musical track.
pub(crate) fn resolve(
    catalog: crate::InstrumentCatalog,
    nodes: &mut [Node],
) -> io::Result<Vec<TrackBinding>> {
    let mut tracks = Vec::<TrackBinding>::new();
    for (voice, node) in nodes.iter().enumerate() {
        // An instance ID on its own names a node for wiring.
        if !node
            .options
            .iter()
            .any(|(k, _)| TRACK_KEYS.contains(&k.as_str()))
        {
            continue;
        }
        let invalid = |reason: &str| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("line {} ({}): {reason}", node.line, node.alias),
            )
        };
        let track = binding(catalog, nodes, voice).map_err(|e| invalid(&e))?;
        for existing in &tracks {
            if existing.id == track.id {
                return Err(invalid("duplicate musical track number"));
            }
            if existing.instrument == track.instrument {
                return Err(invalid("duplicate instrument instance ID"));
            }
            if existing.strip == track.strip
                || (existing.mixer, existing.input) == (track.mixer, track.input)
            {
                return Err(invalid("two tracks claim the same strip or mixer input"));
            }
        }
        tracks.push(track);
    }
    for node in nodes {
        node.options
            .retain(|(key, _)| !TRACK_KEYS.contains(&key.as_str()));
    }
    tracks.sort_unstable_by_key(|track| track.id);
    Ok(tracks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_targets_resolve_in_the_scope_of_the_voice() -> io::Result<()> {
        let source = "patch Rack
node desk mixer4 instance=mixer4.1
node voice tb303 track=1 instance=tb303.1 strip=channel mix=mixer4.1.c
node channel strip
connect tb303.1.out channel.in
connect tb303.1.out channel.key
connect channel.out desk.a
connect channel.out desk.b
connect channel.out desk.c
connect channel.out desk.d
outlet audio desk.dry
end
node rack Rack
output left rack.audio
output right rack.audio";
        let mut patch = crate::compile(source)?;
        let tracks = resolve(crate::BUILTINS, &mut patch.nodes)?;
        assert_eq!(tracks.len(), 1);
        let track = tracks[0];
        assert_eq!(patch.nodes[usize::from(track.mixer)].alias, "rack.desk");
        assert_eq!(patch.nodes[usize::from(track.strip)].alias, "rack.channel");
        assert_eq!(track.input, 2);
        assert_eq!(
            patch.nodes[usize::from(track.mixer)].instance(),
            Some("mixer4.1")
        );
        assert_eq!(
            patch.nodes[usize::from(track.voice)].instance(),
            Some("tb303.1")
        );
        assert!(
            patch
                .nodes
                .iter()
                .all(|node| node.options.iter().all(|(k, _)| k == "instance"))
        );
        Ok(())
    }

    #[test]
    fn instance_declarations_are_checked_before_binding() {
        for id in ["tb303.1", "tr808.2"] {
            let source = format!(
                "node a tb303 instance=tb303.1\nnode b tb303 instance={id}\noutput left a.out\noutput right b.out"
            );
            assert!(crate::compile(&source).is_err(), "accepted {id}");
        }
    }

    #[test]
    fn invalid_or_conflicting_track_assignments_fail_at_bind_time() {
        for (from, to) in [
            ("track=2", "track=1"),
            ("strip=strip2", "strip=strip1"),
            ("mix=mixer.b", "mix=mixer.a"),
            ("mix=mixer.b", "mix=strip2.a"),
            ("mix=mixer.b", "mix=mixer.e"),
            ("mix=mixer.b", "mix=mixer4.01.b"),
            ("mix=mixer.b", "mix=mixer4.1.b"),
            ("strip=strip2", ""),
        ] {
            let mut patch =
                crate::compile(&crate::RACK_3389.replace(from, to)).expect("valid signal graph");
            assert!(
                resolve(crate::BUILTINS, &mut patch.nodes).is_err(),
                "accepted {to}"
            );
        }
    }
}
