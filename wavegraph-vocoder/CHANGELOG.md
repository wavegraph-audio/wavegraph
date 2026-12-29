# Changelog

## 0.3.0 (2026-12-29)

- Stretch time and shift pitch independently on stereo PCM16 with a
  phase vocoder and identity phase locking.
- Choose a 1,024- or 2,048-frame window. Reuse caller-owned scratch
  and a packed real FFT across streams without a heap or `std`.
- Use the software transform or supply a hardware FFT and resampler.
  Requires Rust 1.101 or later.
