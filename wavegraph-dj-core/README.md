# wavegraph-dj-core

Shared `no_std` deck logic for WaveGraph DJ and DJFM.

`Cues` tracks a master cue and eight hot cues. The host supplies frame
positions and applies each returned `Jump` to its playback engine.
`DeckFocus` follows changes in playback across two decks.

Use `decimate::Decimator` to reduce the sample rate of PCM16 streams
by a factor of two or four. Keep its filter state across packets.
