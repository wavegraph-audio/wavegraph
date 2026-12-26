# Changelog

## Unreleased

- Introduce `wavegraph-fft` as a fork of [RustFFT at `02ef21d4`][upstream]
  by Allen Welkie, Elliott Mahler, and the RustFFT contributors. Use
  `wavegraph_fft` in Rust imports.
- Add `Length::is_empty` to check for a zero-length transform.

## RustFFT history

The [upstream changelog][history] records RustFFT releases through 6.4.1.
The [4.0 to 5.0 migration guide][migration] applies to those upstream versions.

[upstream]: https://github.com/ejmahler/RustFFT/tree/02ef21d4cd6333e77b4e17957ac1695ffa80d119
[history]: https://github.com/ejmahler/RustFFT/blob/02ef21d4cd6333e77b4e17957ac1695ffa80d119/CHANGELOG.md
[migration]: https://github.com/ejmahler/RustFFT/blob/02ef21d4cd6333e77b4e17957ac1695ffa80d119/UpgradeGuide4to5.md
