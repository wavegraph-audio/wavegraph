# Changelog

## Unreleased

- Reserve decoder scratch, PCM pages, and page directory entries
  fallibly. Resume resampling across page boundaries to limit temporary
  output to 8 KiB even at low input rates.
- Keep previous display tags when a replacement is too large or its
  storage cannot be reserved.

## 0.3.1 (2026-12-29)

- Read containers and tags with the WaveGraph codecs. Remove the
  remaining Symphonia dependencies from the desktop loader.
- Document the Rust 1.101 requirement for AAC, MP3, and Vorbis.

## 0.3.0 (2026-12-27)

- Decode all seven file formats with the in-tree WaveGraph codecs.
  Use upstream Symphonia for desktop containers and tags.

## 0.2.0 (2026-12-12)

- Load and analyze clips progressively, build waveform peaks, and decode audio with the optional WaveGraph Symphonia 0.6 codecs.
