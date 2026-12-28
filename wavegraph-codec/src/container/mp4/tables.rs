// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Convert movie and fragment tables to sequential chunks. A chunk begins
//! at an absolute byte offset. Its samples are consecutive, with either a
//! fixed size or one length per packet in the segment's size queue.

use super::{
    AudioSpec, Chunk, Defaults, Fragment, LIMIT, MALFORMED, Result, Segment, Source, Span,
};
use core::num::NonZeroU32;

// Four million entries cover more than 24 hours at 44.1 kHz with AAC's
// 1024-frame packets. Limit both allocation and work on sparse files.
const MAX_ROWS: u32 = 4 * 1024 * 1024;

impl Span {
    fn rows(&mut self, source: &mut dyn Source, stride: u32) -> Result<u32> {
        let count = self.word(source)?;
        // A constant stsz sample size implies no rows. In particular,
        // PCM counts frames and can exceed this limit in two minutes.
        if stride != 0 && count > MAX_ROWS {
            return Err(LIMIT);
        }
        let size = u64::from(count)
            .checked_mul(u64::from(stride))
            .ok_or(LIMIT)?;
        if size > self.len() {
            return Err(MALFORMED);
        }
        Ok(count)
    }

    // Both tkhd.track_ID and mdhd.timescale follow two timestamps, each
    // widened from four bytes to eight in version one of the full box.
    fn after_timestamps(mut self, source: &mut dyn Source) -> Result<u32> {
        match self.word(source)? >> 24 {
            0 => self.take(8)?,
            1 => self.take(16)?,
            _ => return Err(MALFORMED),
        };
        self.word(source)
    }
}

impl Segment {
    pub(super) fn read(
        source: &mut dyn Source,
        table: Span,
        mdia: Span,
        spec: AudioSpec,
    ) -> Result<(Self, Option<u64>)> {
        let mut segment = Self::default();
        let mut sizes = table.child(source, b"stsz")?;
        sizes.take(4)?;
        let fixed = sizes.word(source)?;
        let count = sizes.rows(source, if fixed == 0 { 4 } else { 0 })?;
        if count == 0 {
            return Ok((segment, None));
        }
        if fixed == 0 {
            segment.read_sizes(source, &mut sizes, count, 0, 0)?;
        }

        // stco and co64 have the same layout except for the offset width.
        // Each entry begins one chunk. stsc supplies its sample count.
        let (mut offsets, width) = if let Some(offsets) = table.find(source, b"co64")? {
            (offsets, 8)
        } else {
            (table.child(source, b"stco")?, 4)
        };
        offsets.take(4)?;
        let chunks = offsets.rows(source, width)?;
        if chunks == 0 || chunks > count {
            return Err(MALFORMED);
        }
        segment
            .chunks
            .try_reserve_exact(usize::try_from(chunks).map_err(|_| LIMIT)?)
            .map_err(|_| LIMIT)?;
        for _ in 0..chunks {
            let offset = if width == 8 {
                u64::from_be_bytes(offsets.read(source)?)
            } else {
                u64::from(offsets.word(source)?)
            };
            segment.chunks.push_back(Chunk {
                offset,
                count: 0,
                fixed,
            });
        }
        let map = table.child(source, b"stsc")?;
        segment.map_chunks(source, map, count)?;

        // stts gives durations in media ticks. At R frames per second
        // and T ticks per second, D ticks span D*R/T native frames. This
        // is an estimate only, never a reason to trim decoded samples.
        let frames = if let Some(mut times) = table.find(source, b"stts")? {
            times.take(4)?;
            let mut samples = 0_u32;
            let mut ticks = 0_u64;
            for _ in 0..times.rows(source, 8)? {
                let n = times.word(source)?;
                let duration = u64::from(n)
                    .checked_mul(u64::from(times.word(source)?))
                    .ok_or(LIMIT)?;
                ticks = ticks.checked_add(duration).ok_or(LIMIT)?;
                samples = samples.checked_add(n).ok_or(LIMIT)?;
            }
            if samples != count {
                return Err(MALFORMED);
            }
            let scale = mdia.child(source, b"mdhd")?.after_timestamps(source)?;
            let scale = NonZeroU32::new(scale).ok_or(MALFORMED)?;
            let numerator = u128::from(ticks)
                .checked_mul(u128::from(spec.rate))
                .ok_or(LIMIT)?;
            u64::try_from(numerator.div_ceil(u128::from(scale.get()))).ok()
        } else {
            None
        };
        Ok((segment, frames))
    }

    fn map_chunks(&mut self, source: &mut dyn Source, mut map: Span, samples: u32) -> Result<()> {
        // stsc is a run-length encoding. Each one-based first_chunk
        // marks a change in samples_per_chunk. Expand a run only inside
        // the already validated offset table, then reconcile with stsz.
        map.take(4)?;
        let runs = map.rows(source, 12)?;
        if runs == 0 || map.word(source)? != 1 {
            return Err(MALFORMED);
        }
        let mut first = 0;
        let mut total = 0_u32;
        for i in 1..=runs {
            let per_chunk = map.word(source)?;
            if per_chunk == 0 || map.word(source)? != 1 {
                return Err(MALFORMED);
            }
            let end = if i == runs {
                self.chunks.len()
            } else {
                usize::try_from(map.word(source)?.checked_sub(1).ok_or(MALFORMED)?)
                    .map_err(|_| LIMIT)?
            };
            if end <= first || end > self.chunks.len() {
                return Err(MALFORMED);
            }
            for chunk in self.chunks.range_mut(first..end) {
                chunk.count = per_chunk;
                total = total.checked_add(per_chunk).ok_or(LIMIT)?;
            }
            first = end;
        }
        if total != samples {
            return Err(MALFORMED);
        }
        Ok(())
    }

    fn read_sizes(
        &mut self,
        source: &mut dyn Source,
        data: &mut Span,
        count: u32,
        prefix: u64,
        suffix: u64,
    ) -> Result<()> {
        let n = usize::try_from(count).map_err(|_| LIMIT)?;
        if self.sizes.len().checked_add(n).ok_or(LIMIT)?
            > usize::try_from(MAX_ROWS).map_err(|_| LIMIT)?
        {
            return Err(LIMIT);
        }
        self.sizes.try_reserve(n).map_err(|_| LIMIT)?;
        for _ in 0..count {
            data.take(prefix)?;
            self.sizes.push_back(data.word(source)?);
            data.take(suffix)?;
        }
        Ok(())
    }
}

impl Defaults {
    pub(super) fn read(source: &mut dyn Source, movie: Span, track: Span) -> Result<Self> {
        let id = track.child(source, b"tkhd")?.after_timestamps(source)?;
        let mut extensions = movie.child(source, b"mvex")?;
        while let Some((kind, mut entry)) = extensions.next(source)? {
            if &kind != b"trex" {
                continue;
            }
            entry.take(4)?;
            if entry.word(source)? == id {
                if entry.word(source)? != 1 {
                    return Err(MALFORMED);
                }
                entry.take(4)?;
                return Ok(Self {
                    id,
                    size: entry.word(source)?,
                });
            }
        }
        Err(MALFORMED)
    }
}

impl Fragment {
    pub(super) fn samples(
        mut self,
        source: &mut dyn Source,
        defaults: Defaults,
    ) -> Result<Segment> {
        let mut segment = Segment::default();
        while let Some((kind, mut track)) = self.body.next(source)? {
            if &kind != b"traf" {
                continue;
            }
            let mut header = track.child(source, b"tfhd")?;
            let flags = header.word(source)?;
            if header.word(source)? != defaults.id {
                continue;
            }

            // ISO/IEC 14496-12 section 8.8.7. An explicit base overrides
            // the containing moof's position. The track fragment may also
            // override the default sample size inherited from trex.
            let base = if flags & 1 != 0 {
                u64::from_be_bytes(header.read(source)?)
            } else {
                self.anchor
            };
            if flags & 2 != 0 && header.word(source)? != 1 {
                return Err(MALFORMED);
            }
            if flags & 8 != 0 {
                header.take(4)?;
            }
            let fixed = if flags & 16 != 0 {
                header.word(source)?
            } else {
                defaults.size
            };

            let mut offset = base;
            while let Some((kind, mut run)) = track.next(source)? {
                if &kind != b"trun" {
                    continue;
                }
                // Section 8.8.8. Runs without an explicit signed offset
                // continue after the preceding run's final byte.
                let flags = run.word(source)?;
                let count = run.word(source)?;
                if flags & 1 != 0 {
                    let delta = i32::from_be_bytes(run.read(source)?);
                    offset = base.checked_add_signed(i64::from(delta)).ok_or(MALFORMED)?;
                }
                if flags & 4 != 0 {
                    run.take(4)?;
                }
                if count == 0 {
                    continue;
                }
                if count > MAX_ROWS || segment.chunks.len() >= 262_144 {
                    return Err(LIMIT);
                }
                let stride = u64::from((flags & 0xf00).count_ones()) << 2;
                if stride.checked_mul(u64::from(count)).ok_or(LIMIT)? > run.len() {
                    return Err(MALFORMED);
                }
                let start = offset;
                let size = if flags & 0x200 != 0 {
                    // A duration may precede each size. Sample flags and
                    // composition time offsets, when present, come after.
                    let prefix = u64::from((flags & 0x100).count_ones()) << 2;
                    let suffix = u64::from((flags & 0xc00).count_ones()) << 2;
                    let first = segment.sizes.len();
                    segment.read_sizes(source, &mut run, count, prefix, suffix)?;
                    for &n in segment.sizes.range(first..) {
                        offset = offset.checked_add(u64::from(n)).ok_or(LIMIT)?;
                    }
                    0
                } else {
                    if fixed == 0 {
                        return Err(MALFORMED);
                    }
                    let length = u64::from(fixed)
                        .checked_mul(u64::from(count))
                        .ok_or(LIMIT)?;
                    offset = offset.checked_add(length).ok_or(LIMIT)?;
                    fixed
                };
                segment.chunks.push_back(Chunk {
                    offset: start,
                    count,
                    fixed: size,
                });
            }
        }
        Ok(segment)
    }
}
