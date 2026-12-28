# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Share the rack dial artwork, tapered pointer, and continuous dial
  positions with the VIBEFM touch panel.

- Compile the 303 contours, voice, and clean and driven taps from
  `tb303.wg`. Share the accent circuit between playback and envelope
  previews, and keep both oversampled ticks inside the diode ladder.
- Check the compact ladder's stage limits once per pair of filter ticks.
  Keep the checked path for large transients and changes in drive.

## 0.2.0 (2026-12-12)

- Put Overdrive first on the lower row of the encoder faceplate, followed
  by Attack. Keep the stored control order unchanged.
- Give the four live encoder dials a common 20-click sweep. Carry fractional
  steps between turns so the dial and its readout stay in sync.
- Expose all ten native controls and MIDI mappings. Read the editable program,
  sounding value, and automation owner together with `Performance::state`.

## 0.1.2 (2026-12-01)

### Changed

- Share the Q23 render loop between mono graph output and
  `Tb303::process_with_clean_tap`, saving 1,460 bytes of executable SRAM on the FM-1.
- Modulate post-VCA overdrive without copying the 64-byte `VoiceParams`.
- Skip the ladder feedback division when the cutoff repeats. Resonance edits
  still take effect on the first sample of each render span.

## 0.1.1 (2026-12-01)

### Added

- Play the instrument directly with `Tb303::apply` and `Tb303::render`, or 
  send frame-stamped messages through WaveGraph's `Process` trait.


### Changed

- **[BREAKING]** Rename the post-VCA controls from `Message::PedalDrive`,
  `Destination::PedalDrive`, and `Tb303::pedal_drive()` to `Message::Overdrive`,
  `Destination::Overdrive`, and `Tb303::overdrive()` (amount from 0 to 1).
  Code that used `Destination::Overdrive` to modulate the **filter input**
  must switch to `Destination::FilterDrive`. Rename `Message::OverdriveDb`
  to `Message::FilterDriveDb` and `VoiceParams::overdrive_db` to
  `VoiceParams::filter_drive_db` (0 to +36 dB).

### Removed

- **[BREAKING]** Remove the `raw` feature, standalone `Voice`, and CHOMPI effects rack.
  Select the oscillator with `VoiceParams::waveform`. The envelope preview
  and plate reverb are available in the `envelopes` and `reverb` modules.

## 0.1.0 (2026-12-01) [YANKED]
Initial release
