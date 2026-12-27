# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.3.0 (2026-12-27)

- Advance ADSR envelopes across constant or inaudible spans with
  `advance_if_constant` and `advance_by`.

## 0.2.0 (2026-12-12)

- Rename the crate from `wavegraph-adsr` to `wavegraph-envelopes`. Its ADSR
  types and timing table are available under `wavegraph_envelopes::adsr`.
- Add const-generic linear envelopes and the Alpha Juno / MKS-50 timing
  used by Hoover.

## 0.1.0 (2026-12-01, wavegraph-adsr)
Initial release
