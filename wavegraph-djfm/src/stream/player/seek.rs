//! Recall cues in source frames, independent of the mixer clock and pitch.
//! Reposition inside the PCM ring whenever possible. Outside that window,
//! recover a packet boundary and let the normal alternating decoder turns
//! run silently up to the requested sample.

use super::{
    BACK, BLOCK, Backfill, CAPACITY, Controls, Estimate, FRAME, File, HISTORY, Platter, Queue,
    Reader, Workspace, access,
};

impl Queue {
    // During reverse playback, the decoder runs forward through a
    // preceding interval. The audible producer stays where it was
    // until the decoder catches up after the user releases the key.
    pub(super) fn decoder_end(&self) -> u32 {
        self.backfill
            .map_or_else(|| self.producer(), |fill| fill.next)
    }

    pub(super) fn oldest(&self) -> u32 {
        self.consumed
            .saturating_sub(u32::try_from(self.history).expect("history"))
    }

    pub(super) fn room(&self) -> usize {
        let Some(fill) = self.backfill else {
            return self.free();
        };
        // The existing prefix overlaps the returning decoder. Count
        // those samples towards its packet budget, but exclude the
        // reserved interval until every sample there has been written.
        let overlap = usize::try_from(self.producer().saturating_sub(fill.next)).expect("frame");
        let reserved = if fill.next < fill.edge {
            usize::try_from(fill.edge - fill.first).expect("history")
        } else {
            0
        };
        self.free().saturating_sub(reserved).saturating_add(overlap)
    }

    pub(super) fn feed(&mut self, pos: u32, x: usize, column: u8, chunk: &[[i16; 2]]) {
        let Some(mut fill) = self.backfill else {
            self.trace.record(pos, x, column);
            self.append(chunk);
            return;
        };
        let end = pos + u32::try_from(chunk.len()).expect("one column");
        if pos < fill.edge && end > fill.first && self.oldest() == fill.edge {
            // Both directions of DAC travel preserve the absolute
            // mapping while this interval is reserved. A cue or forward
            // movement can retire the edge, invalidating the whole fill.
            let from = pos.max(fill.first);
            let to = end.min(fill.edge);
            let start = usize::try_from(from - pos).expect("chunk");
            let count = usize::try_from(to - from).expect("chunk");
            let back = usize::try_from(self.consumed - from).expect("history");
            let dest = (self.first + CAPACITY - back) % CAPACITY;
            let n = count.min(CAPACITY - dest);
            self.pcm[dest..dest + n].copy_from_slice(&chunk[start..start + n]);
            self.pcm[..count - n].copy_from_slice(&chunk[start + n..start + count]);
            self.earlier_peak(from, fill.first, column);
            if to == fill.edge {
                self.history += usize::try_from(fill.edge - fill.first).expect("history");
                self.trace.first_bin = self.trace.first_bin.min(fill.first / super::LIVE_FRAMES);
            }
        }
        // On release, bypass already retained samples exactly once.
        // A packet spanning the far end appends only its new suffix.
        let far = self.producer();
        if end >= far {
            let skip = usize::try_from(far - pos).expect("retained prefix");
            if skip < chunk.len() {
                self.trace.record(far, x, column);
                self.append(&chunk[skip..]);
            }
            self.backfill = None;
        } else {
            fill.next = end;
            self.backfill = Some(fill);
        }
    }

    // Preserve the live peaks and ANLZ window at the current head.
    // An older bin can reuse the far end of the live ring. Shorten
    // its upper bound before overwriting the corresponding column.
    fn earlier_peak(&mut self, pos: u32, first: u32, column: u8) {
        use super::{LIVE_COLUMNS, LIVE_FRAMES};
        let bin = pos / LIVE_FRAMES;
        if self.trace.decoded(bin).is_some() {
            return;
        }
        let runs = LIVE_FRAMES / 64;
        let bins = u32::try_from(LIVE_COLUMNS).expect("columns");
        let trace = &mut self.trace;
        trace.first_bin = trace
            .first_bin
            .max(trace.end.div_ceil(runs).saturating_sub(bins));
        trace.end = trace.end.min((bin + bins) * runs);
        let cell = &mut trace.columns[usize::try_from(bin).expect("column") % LIVE_COLUMNS];
        if pos == first || pos.is_multiple_of(LIVE_FRAMES) || column & 31 > *cell & 31 {
            *cell = column;
        }
    }

    pub(super) fn position(&mut self, frame: u32) {
        self.consumed = frame;
        self.trace.head = frame / 64;
        // One 75 Hz row consumes 44100 / 75 = 588 or 48000 / 75 = 640
        // source frames. This follows bends, pitch, and actual starvation.
        self.trace.detail.head = frame / if self.trace.rate48 { 640 } else { 588 };
    }

    /// The decoder owns the far end of the ring. Neither the platter
    /// nor a jump within retained audio can change its position.
    pub(super) fn producer(&self) -> u32 {
        self.consumed
            .saturating_add(u32::try_from(self.len).expect("ring length"))
    }

    /// Repartition the occupied arc at a known point in that arc,
    /// including the end while skipping the prefix of a packet.
    pub(super) fn advance_to(&mut self, frame: u32) {
        let span = self.history + self.len;
        let end = (self.first + self.len) % CAPACITY;
        self.len = usize::try_from(self.producer() - frame).expect("ring length");
        self.history = (span - self.len).min(HISTORY);
        self.first = (end + CAPACITY - self.len) % CAPACITY;
        self.position(frame);
    }

    pub(super) fn recall(&mut self, target: u32) -> bool {
        // The upper endpoint is exclusive. A frame there has yet to
        // be decoded, and a previous deck's sample may occupy its cell.
        let oldest = self
            .consumed
            .saturating_sub(u32::try_from(self.history).expect("history"));
        if !(oldest..self.producer()).contains(&target) {
            return false;
        }
        self.advance_to(target);
        self.backspin = super::Backspin::IDLE;
        self.phase = 0;
        self.platter = Platter::new();
        self.wheel = 0;
        self.refilling = false;
        true
    }
}

/// At 32 kb/s and 48 kHz, 144 * 32000 / 48000 = 96 bytes per frame.
/// After the header, CRC, and stereo side information, 58 bytes remain.
/// MPEG-1 can refer back 511 bytes, so nine frames cover the reservoir.
/// A tenth restores the overlap and polyphase filter before the earliest
/// retained sample. See ISO/IEC 11172-3, Layer III main_data_begin.
const WARM: usize = 10 * FRAME + HISTORY;

/// Index a boundary every 8192 frames, or every native FLAC packet.
/// MP3 needs the whole PCM ring and its reservoir warmup covered.
const STRIDE: u32 = 8192;
const NEAR: usize = 12;
const _: () = assert!((NEAR - 1) * STRIDE as usize > CAPACITY + WARM);
const FAR: usize = 4;
// At 48 kHz the oldest of eight anchors spaced by 32 buckets is
// at least 7 * 32 * 8192 / 48000 = 38.2 seconds behind the producer
// once filled by continuous forward playback.
const LONG: usize = 8;
const MARKS: usize = 9;

#[derive(Clone, Copy)]
struct Bookmark {
    cursor: File,
    frame: u32,
    skip: u16,
    phase: u8,
    // Number of complete MP3 packets to decode before retaining PCM.
    // Zero means use the conservative ten-packet restart distance.
    mp3_warmup: u8,
}

// The extra byte uses the padding following the decimator phase.
const _: () = assert!(size_of::<Bookmark>() <= size_of::<File>() + 8);

/// ISO/IEC 11172-3, Layer III main_data_begin can reach back 511 bytes.
/// Each admitted MPEG-1 stereo packet has a four-byte header, at most
/// two CRC bytes, and 32 bytes of side information. Subtract all 38
/// even on unprotected packets. The remaining bytes bound how far
/// the reservoir has advanced since a known packet boundary.
fn mp3_warmup(frames: u32, bytes: u64) -> Option<u8> {
    let packet = u32::try_from(FRAME).expect("MPEG frame");
    let count = frames / packet;
    if !frames.is_multiple_of(packet) || !(1..=8).contains(&count) {
        return None;
    }
    // Once the entire lookback fits, one more packet supplies two
    // granules. The first rebuilds hybrid overlap and the second fills
    // the 16 synthesis slots with 18 new subband time samples.
    let needed = 511 + 38 * u64::from(count);
    (bytes >= needed).then(|| u8::try_from(count + 1).expect("at most nine"))
}

// Fit as many full FAT cursors as possible into the deck's codec slot.
// Keeping the cluster and offset together avoids a walk from the start
// of the file on fragmented drives. At 4096 frames per packet and
// 48 kHz, 180 consecutive boundaries span over 15 seconds.
const PACKETS: usize = super::SLOT_BYTES / size_of::<Option<Bookmark>>();

pub(super) struct Index([Option<Bookmark>; PACKETS]);

impl Index {
    pub(super) const EMPTY: Self = Self([None; PACKETS]);
}

/// Pin the packet preceding each saved cue before the rolling cache
/// evicts it. A second, coarser ring covers short backward searches.
pub(super) struct Bookmarks {
    entries: [Option<Bookmark>; NEAR + FAR + LONG + MARKS],
}

impl Bookmarks {
    pub(super) const EMPTY: Self = Self {
        entries: [None; NEAR + FAR + LONG + MARKS],
    };

    fn before(&self, frame: u32) -> Option<Bookmark> {
        self.entries
            .iter()
            .flatten()
            .filter(|b| b.frame <= frame)
            .max_by_key(|b| b.frame)
            .copied()
    }

    // Use a shorter warmup only for a reverse fill. Leave cue pins and
    // the long-range restart policy intact if no measured cursor fits.
    fn reverse_limit(&self, first: u32, fallback: u32) -> u32 {
        let packet = u32::try_from(FRAME).expect("MPEG frame");
        self.entries[..NEAR]
            .iter()
            .flatten()
            .filter(|b| {
                b.mp3_warmup != 0
                    && first.saturating_sub(b.frame) >= u32::from(b.mp3_warmup) * packet
            })
            .fold(fallback, |limit, b| limit.max(b.frame))
    }
}

impl Reader<'_> {
    fn cursors(&self) -> impl Iterator<Item = &Bookmark> {
        let extra: &[Option<Bookmark>] = match &*self.codec {
            Workspace::Flac(index) => &index.0,
            Workspace::Mp3(_) | Workspace::Aac(_) => &[],
        };
        self.bookmarks.entries.iter().chain(extra).flatten()
    }

    fn restart_limit(&self, frame: u32) -> u32 {
        self.limit(frame, HISTORY)
    }

    fn limit(&self, frame: u32, history: usize) -> u32 {
        // Only MP3 has a bit reservoir. FLAC and PCM start at their
        // own packet boundaries without depending on earlier samples.
        if matches!(self.codec, Workspace::Aac(_)) {
            // Decode a complete preceding window to reconstruct the overlap.
            // A second window restores its previous window shape.
            frame.saturating_sub(u32::try_from(2048 + history).expect("AAC preroll"))
        } else if self.flac.is_none() && self.raw.is_none() {
            frame.saturating_sub(u32::try_from(10 * FRAME + history).expect("MP3 preroll"))
        } else if self.flac.as_ref().is_some_and(|s| s.factor == 1) {
            // Independent FLAC packets need no filter warmup at native
            // rate. Even 32 unnecessary samples would cost another read
            // and decode when the stroke starts at a packet boundary.
            frame.saturating_sub(u32::try_from(history).expect("history"))
        } else {
            // Keep a full reverse stroke, plus 32 frames of filter
            // warmup. Two 31-tap filters span 30 + 2*30 native
            // intervals, fewer than 23 output periods at 4:1.
            frame.saturating_sub(u32::try_from(history + 32).expect("history"))
        }
    }

    pub(super) fn remember(
        &mut self,
        i: usize,
        input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
        end: u32,
        frames: usize,
    ) {
        let start = end - u32::try_from(frames).expect("one packet");
        // Measure actual file distances, including VBR and padding.
        // The slot for the packet start still holds the previous boundary
        // when this packet crosses into the next bucket.
        let cursor = self.cursor.expect("open stream");
        let slot = usize::try_from(start / STRIDE).expect("bucket") % NEAR;
        if self.raw.is_none()
            && matches!(self.codec, Workspace::Mp3(_))
            && let Some(b) = &mut self.bookmarks.entries[slot]
            && b.mp3_warmup == 0
            && let Some(span) = end.checked_sub(b.frame)
            && let Some(bytes) = cursor.position().checked_sub(b.cursor.position())
            && let Some(warmup) = mp3_warmup(span, bytes)
        {
            b.mp3_warmup = warmup;
        }

        let bucket = end / STRIDE;
        let coarse = bucket != start / STRIDE;
        let stride = self
            .flac
            .as_ref()
            .filter(|s| s.factor == 1)
            .map_or(STRIDE, |s| u32::try_from(s.block).expect("FLAC block"));
        let near = end / stride;
        if near == start / stride && !coarse {
            return;
        }

        // Pin only at bucket boundaries. The controls lock covers the
        // snapshot alone, never a search or a filesystem operation.
        let mut markers = [None; MARKS];
        input(&mut |c| markers = c.cues[i].markers());
        for (slot, marker) in markers.into_iter().enumerate() {
            if let Some(frame) = marker.and_then(|m| u32::try_from(m).ok()) {
                self.bookmarks.entries[NEAR + FAR + LONG + slot] =
                    self.bookmarks.before(self.restart_limit(frame));
            }
        }

        let (cursor, skip) = self
            .flac
            .as_ref()
            .map_or((cursor, 0), |s| s.bookmark(cursor));
        let entry = Some(Bookmark {
            cursor,
            frame: end,
            skip,
            phase: self.down.phase(),
            mp3_warmup: 0,
        });
        let near = usize::try_from(near).expect("32-bit frame");
        // Choose a slot by absolute source position. Repeated sweeps
        // over the same packet refresh one slot, preserving both the
        // earlier boundaries and the separately pinned cue positions.
        if let Workspace::Flac(index) = self.codec {
            index.0[near % PACKETS] = entry;
        }
        self.bookmarks.entries[near % NEAR] = entry;
        if !coarse {
            return;
        }
        let bucket = usize::try_from(bucket).expect("32-bit frame");
        // Every eighth bucket starts about 1.5 seconds after the prior one.
        if bucket.is_multiple_of(8) {
            self.bookmarks.entries[NEAR + (bucket / 8) % FAR] = entry;
        }
        if bucket.is_multiple_of(32) {
            self.bookmarks.entries[NEAR + FAR + (bucket / 32) % LONG] = entry;
        }
    }

    /// Return true if this deck can sound on the next audio block.
    /// Otherwise a single packet per pump keeps both decks serviced.
    pub(super) fn jump(&mut self, revision: u8, target: u32) -> bool {
        self.revision = revision;
        let prior = core::mem::replace(&mut self.target, target);
        if !self.primed && prior == target {
            // Releasing a pad while its recall is in flight just changes
            // whether the motor should run once the target is ready.
            return false;
        }
        if self.primed && access(self.pipe, |q| q.recall(target)) {
            return true;
        }

        // A new explicit seek can supersede an earlier reverse fill.
        // Its decoder cursor may trail the end of the playable suffix.
        let (end, filling) = access(self.pipe, |q| (q.decoder_end(), q.backfill.is_some()));
        let frame = self.restart(
            end,
            target,
            self.restart_limit(target),
            filling || (!self.primed && target < prior),
        );
        self.primed = false;
        *self.estimate = Estimate::EMPTY;
        self.crossover = wavegraph_media::waveform::Crossover::ZERO;
        access(self.pipe, |q| q.restart_at(frame));
        false
    }

    /// Start decoding an earlier interval while the current one plays.
    /// Never change the deck revision or replace the track's waveform.
    pub(super) fn backspin(&mut self) -> bool {
        let (end, edge, history, writing) = access(self.pipe, |q| {
            (
                q.decoder_end(),
                q.oldest(),
                q.history,
                q.backfill.is_some_and(|f| f.next < f.edge),
            )
        });
        if writing {
            return true;
        }
        // With a 3456-frame interval, even a 4096-frame recording
        // repeatedly decodes the same FLAC packets. Fit a whole native
        // packet and slide the earliest sample onto a known boundary.
        // The next interval then ends exactly where this decode starts.
        let native = self.flac.as_ref().is_some_and(|s| s.factor == 1);
        let span = if native { BACK.max(BLOCK) } else { BACK };
        if edge == 0 {
            return false;
        }
        let mut first = edge.saturating_sub(u32::try_from(span).expect("history"));
        if native && first != 0 {
            first = self
                .cursors()
                .map(|b| b.frame)
                .filter(|frame| (first..edge).contains(frame))
                .min()
                .unwrap_or(first);
        }
        let reserve = usize::try_from(edge - first).expect("history");
        // Hold at least the same forward tail as two worst-case reverse
        // packets. A 4096-frame packet instead of 4608 buys 512 extra
        // frames of lead (9 ms at 44.1 kHz and 1.25x) without shrinking
        // the forward playback ring or accepting a partial packet.
        if history > 2 * span - reserve {
            return false;
        }
        let mut limit = self.limit(edge, reserve);
        if self.raw.is_none() && matches!(self.codec, Workspace::Mp3(_)) {
            limit = self.bookmarks.reverse_limit(first, limit);
        }
        let next = self.restart(end, edge, limit, true);
        *self.estimate = Estimate::EMPTY;
        self.crossover = wavegraph_media::waveform::Crossover::ZERO;
        access(self.pipe, |q| {
            // Only the far tail is expendable. The old samples remain
            // available even if a USB read crosses several DAC blocks.
            q.len = q.len.min(CAPACITY - q.history - reserve);
            q.eof = false;
            q.backfill = Some(Backfill { next, first, edge });
        });
        true
    }

    fn restart(&mut self, end: u32, target: u32, limit: u32, force: bool) -> u32 {
        // A WAV or AIFF payload starts at a known FAT cursor. A distant
        // rewind can skip directly from there without decoding the prefix.
        let saved = self
            .cursors()
            .filter(|b| b.frame <= limit)
            .max_by_key(|b| b.frame)
            .copied()
            .or_else(|| {
                self.raw.as_ref()?.origin.map(|cursor| Bookmark {
                    cursor,
                    frame: 0,
                    skip: 0,
                    phase: 0,
                    mp3_warmup: 0,
                })
            });
        let mut frame = end;
        // Reversing a search during MP3 preroll can move its destination
        // into the reservoir warmup. Recompute the safe restart point
        // rather than exposing those samples through the scratch history.
        if force || target < end || saved.is_some_and(|b| b.frame > end) {
            let Some(b) = saved else {
                self.rewind_decoder();
                return 0;
            };
            self.cursor = Some(b.cursor);
            frame = b.frame;
            // The codec counts native frames, while all cue points count
            // queue frames. For factor M, emitting n frames consumes
            // n*M - phase input frames. This holds for odd FLAC blocks too.
            if let Some(raw) = &mut self.raw {
                let total = end * raw.factor - u32::from(self.down.phase()) + raw.remaining;
                raw.remaining = total - (frame * raw.factor - u32::from(b.phase));
                raw.skip = 0;
            } else if let Some(flac) = &mut self.flac {
                let factor = u64::from(flac.factor);
                let used = u64::from(end) * factor - u64::from(self.down.phase());
                let total = used + flac.remaining.unwrap_or_default();
                let native = u64::from(frame) * factor - u64::from(b.phase);
                flac.restore(b.cursor, b.skip, total, native);
            } else if let Workspace::Mp3(mp3) = self.codec {
                mp3.reset();
            } else if let Workspace::Aac(aac) = self.codec {
                aac.restart(frame);
            }
            self.down = super::Decimator::new(b.phase);
        }

        // On a fresh search, keep any short suffix for reverse strokes.
        // For long PCM skips the exact byte offset is cheaper than reading
        // every intermediate sector. Compressed tracks use whole packets.
        if let Some(raw) = &mut self.raw
            && (force || target.saturating_sub(frame) > STRIDE)
        {
            // Skip whole decimation periods. Keep enough lead-in for
            // the filter to settle before the earliest audible frame.
            let jump = limit.saturating_sub(frame).min(raw.remaining / raw.factor);
            raw.skip = jump * raw.factor;
            frame += jump;
            if jump != 0 {
                self.down = super::Decimator::new(0);
            }
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp3_lookback_counts_only_payload_and_includes_synthesis() {
        let packet = u32::try_from(FRAME).expect("packet");
        assert_eq!(mp3_warmup(packet, 548), None);
        assert_eq!(mp3_warmup(packet, 549), Some(2));
        assert_eq!(mp3_warmup(2 * packet, 586), None);
        assert_eq!(mp3_warmup(2 * packet, 587), Some(3));
        assert_eq!(mp3_warmup(8 * packet, 8 * 96), None);
        assert_eq!(mp3_warmup(packet + 1, 1000), None);
    }
}
