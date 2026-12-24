//! Decode one MP3 or native FLAC frame, or one PCM block, per USB turn.
//! The two cursors, bit reservoirs, and synthesis histories are independent.
//! The packet and stereo output planes are shared by alternating turns.

use super::{Format, OUTPUT_FRAMES, State, Trace, Window, estimate::Estimate};
use crate::browser::analysis::Detail;
use crate::controls::{Controls, Settings};
use core::cell::RefCell;
use critical_section::Mutex;
use fm1_fat32::{BlockDevice, Error, File, Volume};
use symphonia_bundle_mp3::{MpaFrameDecoder, MpaFrameInfo};
use symphonia_core::{
    codecs::audio::{AudioDecoderOptions, well_known::CODEC_ID_MP3},
    packet::PacketRef,
    units::{Duration, Timestamp},
};

mod flac;
mod pcm;

const FRAME: usize = 1152;
const BLOCK: usize = 4608;
const CAPACITY: usize = 8192;
// FLAC, WAV, and AIFF output left-aligned integers. MP3 borrows the same 32-bit
// storage as floats only for the duration of one decode and downmix.
type Planes = [[i32; BLOCK]; 2];
type Pipe = Mutex<RefCell<Queue>>;

struct Queue {
    pcm: [i16; CAPACITY],
    first: usize,
    len: usize,
    phase: usize,
    consumed: u32,
    trace: Trace,
    rate48: bool,
    eof: bool,
}

impl Queue {
    const fn new() -> Self {
        Self {
            pcm: [0; CAPACITY],
            first: 0,
            len: 0,
            phase: 0,
            consumed: 0,
            trace: Trace::EMPTY,
            rate48: false,
            eof: false,
        }
    }

    fn reset(&mut self) {
        self.rewind();
        self.trace.overview.fill(0);
        self.trace.bpm = 0;
        self.trace.key = "";
    }

    fn rewind(&mut self) {
        // No need to clear 16 KiB under the interrupt mask. The length
        // makes every old sample unreachable, including the right tap.
        // Invalidate the detail window but retain the same track's
        // accumulated overview across CUE and automatic return at EOF.
        self.first = 0;
        self.len = 0;
        self.phase = 0;
        self.consumed = 0;
        self.trace.head = 0;
        self.trace.end = 0;
        self.trace.progress = 0;
        self.trace.frames = 0;
        self.trace.detail.head = 0;
        self.trace.detail.end = 0;
        self.trace.detail.total = 0;
        self.rate48 = false;
        self.eof = false;
    }

    fn append(&mut self, chunk: &[i16]) {
        let at = (self.first + self.len) % CAPACITY;
        let n = chunk.len().min(CAPACITY - at);
        self.pcm[at..at + n].copy_from_slice(&chunk[..n]);
        self.pcm[..chunk.len() - n].copy_from_slice(&chunk[n..]);
        self.len += chunk.len();
    }

    fn pull(&mut self, deck: Settings, out: &mut Window) {
        out.step = 0;
        out.starved = false;
        out.seconds = 0;
        if !deck.usb || deck.usb_audio != State::Ready {
            return;
        }
        let rate = if self.rate48 { 48000 } else { 44100 };
        out.seconds = self.consumed / rate;
        if !deck.playing {
            return;
        }

        // Input frames per DAC frame equal rate * 544 / 24000000.
        // Scaling by 65536 gives 65510 at 44.1 kHz or 71303 at 48 kHz.
        // Pitch and rim or panel bend are in tenths of one percent.
        let bend = (40 * i16::from(deck.nudge) + i16::from(deck.bend)).clamp(-40, 40);
        let speed = usize::try_from(1000 + deck.pitch.clamp(-80, 80) + bend).expect("positive");
        let unity = if self.rate48 { 71303 } else { 65510 };
        let step = (unity * speed + 500) / 1000;
        let end = self.phase + OUTPUT_FRAMES * step;
        let needed = ((end - step) >> 16) + 2;
        if self.len < needed && !self.eof {
            // A read stall must never advance either the head or the clock.
            out.starved = true;
            return;
        }
        if self.len == 0 {
            return;
        }

        // Copy at most two contiguous spans. Only an actual end of file
        // permits interpolation into silence beyond the final sample.
        let count = needed.min(self.len);
        let n = count.min(CAPACITY - self.first);
        out.pcm[..n].copy_from_slice(&self.pcm[self.first..self.first + n]);
        out.pcm[n..count].copy_from_slice(&self.pcm[..count - n]);
        out.pcm[count..needed].fill(0);
        out.phase = self.phase;
        out.step = step;

        let used = (end >> 16).min(self.len);
        self.phase = end & 65535;
        self.first = (self.first + used) % CAPACITY;
        self.len -= used;
        self.consumed = self
            .consumed
            .saturating_add(u32::try_from(used).expect("one block"));
        self.trace.head = self.consumed / 64;
        // One 75 Hz row consumes 44100 / 75 = 588 or 48000 / 75 = 640
        // source frames. This follows bends, pitch and actual starvation.
        self.trace.detail.head = self.consumed / if self.rate48 { 640 } else { 588 };
        out.seconds = self.consumed / rate;
    }
}

fn access<T>(pipe: &Pipe, f: impl FnOnce(&mut Queue) -> T) -> T {
    critical_section::with(|cs| f(&mut pipe.borrow(cs).borrow_mut()))
}

#[cfg(target_os = "none")]
static PIPES: [Pipe; 2] = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];

#[cfg(target_os = "none")]
pub(crate) fn trace(i: usize) -> Trace {
    access(&PIPES[i], |q| q.trace)
}

#[cfg(target_os = "none")]
pub(crate) fn pull(i: usize, deck: Settings, out: &mut Window) {
    access(&PIPES[i], |q| q.pull(deck, out));
}

fn decoder() -> MpaFrameDecoder {
    MpaFrameDecoder::mp3(AudioDecoderOptions::DEFAULT.gapless(false))
}

struct Reader<'a> {
    codec: &'a mut MpaFrameDecoder,
    flac: Option<flac::Stream>,
    raw: Option<pcm::Stream>,
    pipe: &'a Pipe,
    start: Option<File>,
    cursor: Option<File>,
    revision: u8,
    primed: bool,
    detect: bool,
    detail: Option<Detail>,
    detail_file: Option<File>,
    estimate: &'a mut Estimate,
}

impl<'a> Reader<'a> {
    fn new(codec: &'a mut MpaFrameDecoder, pipe: &'a Pipe, estimate: &'a mut Estimate) -> Self {
        Self {
            codec,
            flac: None,
            raw: None,
            pipe,
            start: None,
            cursor: None,
            revision: 0,
            primed: false,
            detect: true,
            detail: None,
            detail_file: None,
            estimate,
        }
    }

    fn rewind(&mut self, revision: u8) {
        self.revision = revision;
        self.primed = false;
        self.cursor = self.start;
        self.detail_file = self.detail.map(|d| d.anchor);
        *self.estimate = Estimate::EMPTY;
        access(self.pipe, Queue::rewind);
        self.flac = None;
        self.raw = None;
        self.codec.reset();
    }

    /// Advance the validated detail cursor only when neither deck
    /// needs more audio. A seek would walk the FAT from the first
    /// cluster, so resume the saved cursor even on a fragmented stick.
    async fn refill_detail<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        packet: &mut Packet,
    ) -> Result<bool, Error<D::Error>> {
        let (Some(detail), Some(file)) = (self.detail, self.detail_file.as_mut()) else {
            return Ok(false);
        };
        let (head, end) = access(self.pipe, |q| (q.trace.detail.head, q.trace.detail.end));
        // At 192 remaining rows we still have 70 beyond the bottom
        // edge. Advancing another 256 leaves 512 - 192 - 256 = 64
        // rows of history, enough even when GLO hides the overviews.
        let offset = end * 2;
        if offset >= detail.columns || end > head + 192 {
            return Ok(false);
        }
        if end == 0
            && detail.skip != 0
            && volume.read_file(file, &mut packet[..detail.skip]).await? != detail.skip
        {
            return Err(Error::TruncatedFile);
        }
        let n = usize::try_from((detail.columns - offset).min(512)).expect("sector");
        if volume.read_file(file, &mut packet[..n]).await? != n {
            return Err(Error::TruncatedFile);
        }
        // Collapse pairs in place, keeping the intensity bits of the
        // taller column. A final odd column stands on its own.
        for i in 0..n.div_ceil(2) {
            let a = packet[2 * i];
            let b = packet[(2 * i + 1).min(n - 1)];
            packet[i] = if a & 31 > b & 31 { a } else { b };
        }
        access(self.pipe, |q| {
            q.trace
                .detail
                .append(&packet[..n.div_ceil(2)], detail.columns.div_ceil(2))
        });
        Ok(true)
    }
}

enum Outcome {
    Frame(usize),
    End,
    Unsupported(Format),
    Failed,
}

/// ISO/IEC 11172-3 gives a Layer III frame length in bytes of
/// floor(144 * bitrate / sample_rate) + padding. At 320 kb/s and
/// 44.1 kHz this is at most 1045, including the four-byte header.
const MP3_BYTES: usize = 1045;

// A verbatim 24-bit stereo block needs 4608 * 6 = 27648 bytes
// plus framing. Leave space for two bytes of next-frame sync.
const LIMIT: usize = 28 * 1024;
type Packet = [u8; LIMIT + 2];

async fn read_frame<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    packet: &mut Packet,
    codec: &mut MpaFrameDecoder,
    stream: &mut Option<flac::Stream>,
    raw: &mut Option<pcm::Stream>,
    pcm: &mut Planes,
) -> Result<Outcome, Error<D::Error>> {
    if let Some(flac) = stream {
        return flac.next(volume, file, packet, pcm).await;
    }
    let first = file.position() == 0;
    if let Some(track) = raw {
        return track.next(volume, file, packet, pcm).await;
    }
    if file.position() == file.size() {
        return Ok(Outcome::End);
    }
    if volume.read_file(file, &mut packet[..4]).await? != 4 {
        return Ok(Outcome::Failed);
    }

    // ID3v2.2 through v2.4 use four synchsafe bytes (7 bits each).
    // The size excludes the header and the optional v2.4 footer.
    if file.position() == 4 && &packet[..3] == b"ID3" {
        if !(2..=4).contains(&packet[3])
            || volume.read_file(file, &mut packet[4..10]).await? != 6
            || packet[6..10].iter().any(|b| *b >= 128)
        {
            return Ok(Outcome::Failed);
        }
        let body = packet[6..10]
            .iter()
            .fold(0_u64, |n, b| (n << 7) | u64::from(*b));
        let footer = packet[3] == 4 && packet[5] & 16 != 0;
        let offset = 10 + body + 10 * u64::from(footer);
        if offset + 4 > file.size() {
            return Ok(Outcome::Failed);
        }
        volume.seek(file, offset).await?;
        if volume.read_file(file, &mut packet[..4]).await? != 4 {
            return Ok(Outcome::Failed);
        }
    }
    if &packet[..3] == b"TAG" && file.size() - file.position() == 124 {
        return Ok(Outcome::End);
    }

    if first && &packet[..4] == b"fLaC" {
        return flac::start(volume, file, packet, pcm, stream).await;
    }
    if first && matches!(&packet[..4], b"RIFF" | b"FORM") {
        return pcm::start(volume, file, packet, pcm, raw).await;
    }

    // The fork retains its audio specification across reset. Restrict
    // every stream to the same stereo layout and sample rate. Parse each
    // header afresh so bitrate and padding may vary between packets.
    // The first 15 bits must encode sync, MPEG-1, and Layer III. Either
    // value of the final protection bit is valid.
    if packet[0] != 0xff || packet[1] & 0xfe != 0xfa {
        let format = match &packet[..4] {
            b"RF64" => Format::Encoding,
            b"OggS" => Format::Ogg,
            _ => Format::Other,
        };
        return Ok(Outcome::Unsupported(format));
    }
    let Ok(info) = MpaFrameInfo::parse([packet[0], packet[1], packet[2], packet[3]]) else {
        return Ok(Outcome::Unsupported(Format::Other));
    };
    if info.spec.rate() != 44100 {
        return Ok(Outcome::Unsupported(Format::Mp3Rate));
    }
    if info.spec.channels().count() != 2 {
        return Ok(Outcome::Unsupported(Format::Channels));
    }
    if info.codec != CODEC_ID_MP3
        || usize::from(info.frames) != FRAME
        || !(4..=MP3_BYTES).contains(&info.frame_len)
    {
        return Ok(Outcome::Unsupported(Format::Other));
    }
    let payload = &mut packet[4..info.frame_len];
    if volume.read_file(file, payload).await? != payload.len() {
        return Ok(Outcome::Failed);
    }
    let packet = PacketRef::new(
        0,
        Timestamp::new(0),
        Duration::new(u64::from(info.frames)),
        &packet[..info.frame_len],
    );
    let mut floats = pcm
        .each_mut()
        .map(|p| bytemuck::cast_slice_mut::<i32, f32>(p));
    Ok(match codec.decode_into(&packet, &mut floats) {
        Ok(range) if range == (0..FRAME) => Outcome::Frame(FRAME),
        _ => Outcome::Failed,
    })
}

/// DJFM has a mono effects chain per strip. Average L and R before
/// quantizing to PCM16, so correlated full-scale channels do not wrap.
#[allow(
    clippy::cast_possible_truncation,
    reason = "The integer mean fits PCM16 and Rust saturates float casts at both rails."
)]
fn publish(
    pcm: &Planes,
    frames: usize,
    integer: bool,
    pipe: &Pipe,
    x: usize,
    mut analyze: impl FnMut(&[i16]),
) {
    // A pull transfers samples from len to consumed. Their sum is
    // the producer's absolute sample number even if the DAC interrupts.
    // Match the saturating elapsed-time counter on very long tracks.
    let mut pos = access(pipe, |q| {
        q.consumed
            .saturating_add(u32::try_from(q.len).expect("ring length"))
    });
    let mut at = 0;
    while at < frames {
        let offset = usize::from(pos.to_le_bytes()[0] & 63);
        let next = (at + 64 - offset).min(frames);
        let left = &pcm[0][at..next];
        let right = &pcm[1][at..next];
        let mut chunk = [0; 64];
        let mut peak = 0;
        for ((sample, &a), &b) in chunk.iter_mut().zip(left).zip(right) {
            *sample = if integer {
                // Add with a guard bit, then shift once for the mean
                // and 16 more times to retain the top 16 PCM bits.
                ((i64::from(a) + i64::from(b)) >> 17) as i16
            } else {
                let a = f32::from_bits(a.cast_unsigned());
                let b = f32::from_bits(b.cast_unsigned());
                ((a + b) * 16384.0) as i16
            };
            peak = peak.max(sample.unsigned_abs());
        }
        // Round up so quiet attacks survive five-bit quantization.
        // The brightest level uses all three intensity bits, matching
        // the LCD's existing ANLZ column format. Do this outside the mask.
        let level = u8::try_from(peak.div_ceil(1024).min(31)).expect("five bits");
        let column = level | ((level >> 2) << 5);
        access(pipe, |queue| {
            queue.trace.record(pos, x, column);
            queue.append(&chunk[..left.len()]);
        });
        // CPU0 can service a DAC interrupt at any point during analysis.
        // The estimator sees exactly the pre-pitch PCM heard by the strip.
        analyze(&chunk[..left.len()]);
        pos = pos.saturating_add(u32::try_from(left.len()).expect("one column"));
        at = next;
    }
}

pub(crate) struct Player<'a> {
    readers: [Reader<'a>; 2],
    pcm: &'a mut Planes,
    packet: &'a mut Packet,
    next: usize,
}

impl Player<'static> {
    /// Allocate each decoder directly in uninitialized static RAM. Avoid
    /// putting a stereo decoder pair into either stack or the flash image.
    #[cfg(target_os = "none")]
    #[inline(never)]
    pub fn take() -> Self {
        use static_cell::{ConstStaticCell, StaticCell};
        static A: StaticCell<MpaFrameDecoder> = StaticCell::new();
        static B: StaticCell<MpaFrameDecoder> = StaticCell::new();
        static ANALYSIS: StaticCell<[Estimate; 2]> = StaticCell::new();
        let [a, b] = ANALYSIS.init_with(|| [const { Estimate::EMPTY }; 2]);
        static PCM: ConstStaticCell<Planes> = ConstStaticCell::new([[0; BLOCK]; 2]);
        static PACKET: ConstStaticCell<Packet> = ConstStaticCell::new([0; LIMIT + 2]);
        Self {
            readers: [
                Reader::new(A.init_with(decoder), &PIPES[0], a),
                Reader::new(B.init_with(decoder), &PIPES[1], b),
            ],
            pcm: PCM.take(),
            packet: PACKET.take(),
            next: 0,
        }
    }
}

impl Player<'_> {
    pub fn install(&mut self, index: usize, file: File, revision: u8, detect: bool) {
        let reader = &mut self.readers[index];
        access(reader.pipe, Queue::reset);
        reader.detail = None;
        reader.detect = detect;
        reader.start = Some(file);
        reader.rewind(revision);
        self.next = index;
    }

    pub fn attach(&mut self, index: usize, detail: Detail) {
        let reader = &mut self.readers[index];
        if reader.start.is_some() {
            reader.detail = Some(detail);
            reader.detail_file = Some(detail.anchor);
        }
    }

    pub fn clear(&mut self) {
        for reader in &mut self.readers {
            reader.start = None;
            reader.cursor = None;
            reader.detail = None;
            reader.detail_file = None;
            reader.flac = None;
            reader.raw = None;
            access(reader.pipe, Queue::reset);
        }
    }

    /// Alternate decks at packet boundaries. A slow or paused strip
    /// with a full queue must not delay its neighbor. A change of cue
    /// during I/O invalidates the pending result before it can play.
    pub async fn pump<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        input: &mut impl FnMut(&mut dyn FnMut(&mut Controls)),
    ) -> Result<bool, Error<D::Error>> {
        for _ in 0..2 {
            let i = self.next;
            self.next ^= 1;
            let reader = &mut self.readers[i];
            if reader.start.is_none() {
                continue;
            }
            let mut cue = 0;
            input(&mut |controls| cue = controls.decks[i].cue);
            if reader.revision != cue {
                reader.rewind(cue);
            }

            let (len, eof) = access(reader.pipe, |q| (q.len, q.eof));
            if eof {
                if len == 0 {
                    // Re-prime at the beginning, paused. No sample from
                    // the next traversal may follow the last automatically.
                    input(&mut |controls| {
                        let d = &mut controls.decks[i];
                        d.playing = false;
                        d.jump(0);
                    });
                    return Ok(true);
                }
                continue;
            }
            // The first packet always starts with an empty ring. Once
            // identified, reserve the largest legal block for this file.
            let reserve = reader.flac.as_ref().map_or(FRAME, |s| s.block);
            if CAPACITY - len < reserve {
                continue;
            }
            let Some(cursor) = reader.cursor.as_mut() else {
                continue;
            };
            let result = read_frame(
                volume,
                cursor,
                self.packet,
                reader.codec,
                &mut reader.flac,
                &mut reader.raw,
                self.pcm,
            )
            .await;
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(Error::Device(e)) => return Err(Error::Device(e)),
                Err(_) => Outcome::Failed,
            };
            let state = match outcome {
                Outcome::Frame(frames) => {
                    let integer = reader.flac.is_some() || reader.raw.is_some();
                    let rate48 = reader.flac.as_ref().is_some_and(|s| s.rate48)
                        || reader.raw.as_ref().is_some_and(|s| s.rate48);
                    // PCM and most FLAC files declare a frame count.
                    // After the first packet, total = emitted + remaining.
                    // Map the last emitted frame to a column, excluding
                    // tags and the variable compressed packet sizes.
                    let remaining = reader
                        .raw
                        .as_ref()
                        .map(|s| u64::from(s.remaining))
                        .or_else(|| reader.flac.as_ref().and_then(|s| s.remaining));
                    let (at, size) = if let Some(left) = remaining {
                        let emitted = access(reader.pipe, |q| {
                            u64::from(q.consumed)
                                + u64::try_from(q.len + frames).expect("bounded queue")
                        });
                        (emitted, emitted + left)
                    } else {
                        (cursor.position(), cursor.size())
                    };
                    if !reader.primed {
                        access(reader.pipe, |q| {
                            q.rate48 = rate48;
                            if remaining.is_some() {
                                q.trace.frames = u32::try_from(size).unwrap_or_default();
                            }
                        });
                    }
                    let x = (at.saturating_sub(1) * 234) / size;
                    let x = usize::try_from(x).unwrap_or_default();
                    publish(self.pcm, frames, integer, reader.pipe, x, |samples| {
                        if reader.detect {
                            reader.estimate.push(samples, rate48);
                        }
                    });
                    // On CUE the detector restarts at frame zero. Retain
                    // the previous answers until fresh evidence arrives.
                    let bpm = reader.estimate.bpm();
                    let key = reader.estimate.key();
                    access(reader.pipe, |q| {
                        if bpm != 0 {
                            q.trace.bpm = bpm;
                        }
                        if !key.is_empty() {
                            q.trace.key = key;
                        }
                    });
                    if len + frames < 3 * FRAME {
                        State::Loading
                    } else {
                        State::Ready
                    }
                }
                Outcome::End if len != 0 || reader.primed => {
                    access(reader.pipe, |q| q.eof = true);
                    State::Ready
                }
                Outcome::Unsupported(format) if !reader.primed || format == Format::Packet => {
                    State::Unsupported(format)
                }
                _ => State::Failed,
            };

            // 3456 frames give at least 72 ms of lead at normal speed.
            // Once live, a temporary short queue is an underrun, not a cue.
            let rejected = matches!(state, State::Failed | State::Unsupported(_));
            if rejected {
                reader.start = None;
                reader.cursor = None;
                reader.detail = None;
                reader.detail_file = None;
                reader.flac = None;
                reader.raw = None;
                access(reader.pipe, Queue::reset);
            }
            if !reader.primed || rejected {
                reader.primed = state == State::Ready;
                input(&mut |controls| {
                    let d = &mut controls.decks[i];
                    if d.cue == cue || reader.start.is_none() {
                        d.usb_audio = state;
                        if state != State::Ready {
                            d.playing = false;
                        }
                    }
                });
            }
            embassy_futures::yield_now().await;
            return Ok(true);
        }
        // Audio has first refusal on the shared packet buffer. At most
        // one 512-byte detail block before checking both decks again.
        for reader in &mut self.readers {
            match reader.refill_detail(volume, self.packet).await {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(Error::Device(e)) => return Err(Error::Device(e)),
                Err(_) => {
                    reader.detail = None;
                    reader.detail_file = None;
                    access(reader.pipe, |q| q.trace.detail.total = 0);
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    #[test]
    fn exported_waveform_survives_sector_edges_scroll_wrap_and_cue() {
        use crate::browser::{Visual, analysis};
        // The first payload byte is alone at the end of sector two.
        // Three full reads and an odd tail span more than one ring.
        let mut data = b"PMAI".to_vec();
        data.extend(999_u32.to_be_bytes());
        data.extend((1023_u32 + 1751).to_be_bytes());
        data.resize(999, 0);
        data.extend(b"PWV3");
        for n in [24_u32, 24 + 1751, 1, 1751, 0] {
            data.extend(n.to_be_bytes());
        }
        data.extend((0..1751_u32).map(|i| {
            if i.is_multiple_of(2) {
                (i / 2 % 31).to_le_bytes()[0] + 1
            } else {
                0xe0
            }
        }));
        let files = [FileSpec {
            short: "ANLZ0000DAT",
            name: "",
            long: false,
            data: &data,
        }];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let detail = analysis::read(
                &mut volume,
                "/ANLZ0000.DAT".try_into().expect("path"),
                "a.wav",
                &mut Visual::default(),
                &mut async |_| Ok(()),
            )
            .await
            .expect("read")
            .expect("detail");
            assert_eq!(
                (detail.anchor.position(), detail.skip, detail.columns),
                (512, 511, 1751)
            );
            let mut a = decoder();
            let mut b = decoder();
            let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
            let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
            let mut player = Player {
                readers: [
                    Reader::new(&mut a, &pipes[0], &mut first),
                    Reader::new(&mut b, &pipes[1], &mut second),
                ],
                pcm: &mut [[0; BLOCK]; 2],
                packet: &mut [0; LIMIT + 2],
                next: 0,
            };
            let file = volume.open_file("ANLZ0000.DAT").await.expect("anchor");
            player.install(0, file, 0, false);
            player.attach(0, detail);
            let mut d = Controls::new().decks[0];
            d.usb = true;
            d.usb_audio = State::Ready;
            d.playing = true;
            let mut out = Window::SILENT;
            for rate48 in [false, true] {
                let reader = &mut player.readers[0];
                reader.rewind(1);
                access(&pipes[0], |q| {
                    q.rate48 = rate48;
                    assert_eq!(q.trace.window(), (false, 0, 0));
                });
                for at in [0, 64, 320, 576] {
                    access(&pipes[0], |q| {
                        while q.trace.detail.head < at {
                            q.len = CAPACITY;
                            q.pull(d, &mut out);
                        }
                        q.len = 0;
                        q.pull(d, &mut out);
                        assert!(out.starved);
                        assert_eq!(q.trace.detail.head, at);
                    });
                    assert!(
                        reader
                            .refill_detail(&mut volume, player.packet)
                            .await
                            .expect("next 256 rows")
                    );
                    let t = access(&pipes[0], |q| q.trace);
                    assert!(t.detail.ready());
                    assert_eq!(t.detail.total, 876);
                    for offset in -50..=121 {
                        let expected = at
                            .checked_add_signed(offset)
                            .map_or(0, |row| (row % 31).to_le_bytes()[0] + 1);
                        assert_eq!(t.column(offset), expected);
                    }
                }
                access(&pipes[0], |q| {
                    q.trace.detail.head = 875;
                    assert_eq!(q.trace.column(0), (875_u32 % 31 + 1).to_le_bytes()[0]);
                    assert_eq!(q.trace.column(1), 0);
                    assert_eq!(q.trace.cursor(), 233);
                    q.trace.detail.head = 876;
                    assert!(!q.trace.detail.ready());
                });
            }
            player.install(0, file, 2, true);
            assert!(player.readers[0].detail_file.is_none());
            assert_eq!(access(&pipes[1], |q| q.trace.detail.end), 0);
        });
    }

    #[test]
    fn live_trace_follows_source_samples_and_keeps_peaks_across_packet_edges() {
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        let quiet = [[0; BLOCK]; 2];
        let mut impulse = quiet;
        for side in &mut impulse {
            side[42] = i32::MIN;
        }
        // Split a column at a packet boundary. The quiet tail cannot
        // erase an attack from the previous packet.
        publish(&impulse, 43, true, &pipe, 7, |_| {});
        publish(&quiet, 213, true, &pipe, 8, |_| {});
        let mut deck = Controls::new().decks[0];
        deck.usb = true;
        deck.usb_audio = State::Ready;
        deck.playing = true;
        access(&pipe, |q| {
            assert_eq!(q.trace.column(-1), 0);
            assert_eq!(q.trace.column(0), 255);
            assert_eq!(q.trace.column(1), 0);
            assert_eq!(q.trace.column(4), 0);
            let mut out = Window::SILENT;
            q.pull(deck, &mut out);
            assert_eq!(q.trace.head, 1);
            assert_eq!(q.trace.column(-1), 255);
            deck.playing = false;
            q.pull(deck, &mut out);
            assert_eq!(q.trace.head, 1);
            q.rewind();
            assert_eq!(q.trace.column(0), 0);
            assert_eq!(q.trace.overview[7], 255);
            q.reset();
            assert_eq!(q.trace.overview[7], 0);
        });
        // At wraparound, a quiet column must replace the old peak.
        publish(&impulse, 64, true, &pipe, 0, |_| {});
        access(&pipe, |q| {
            q.consumed = 256 * 64;
            q.len = 0;
            q.trace.head = 256;
        });
        publish(&quiet, 64, true, &pipe, 9, |_| {});
        access(&pipe, |q| assert_eq!(q.trace.column(0), 0));
    }

    // Two silent 4096-sample frames. Padding puts the first byte of
    // the second sync at offset 511. Its low byte is in another sector.
    fn silence(rate48: bool) -> Vec<u8> {
        let mut data = b"fLaC\0\0\0\x22".to_vec();
        data.extend([0x10, 0, 0x10, 0]);
        if rate48 {
            // 24-bit stereo with unknown encoded frame sizes.
            data.extend([0; 6]);
            data.extend([0x0b, 0xb8, 3, 0x70, 0, 0, 0x20, 0]);
        } else {
            data.extend([0, 0, 14, 0, 0, 14]);
            data.extend([0x0a, 0xc4, 0x42, 0xf0, 0, 0, 0x20, 0]);
        }
        data.extend([0; 16]);
        if rate48 {
            data.extend([0x81, 0, 1, 0xc1]);
            data.resize(495, 0);
            data.extend([
                0xff, 0xf8, 0xca, 0x1c, 0, 0x2b, 0, 0, 0, 0, 0, 0, 0, 0, 0xd6, 0x83,
            ]);
            data.extend([
                0xff, 0xf8, 0xca, 0x1c, 1, 0x2c, 0, 0, 0, 0, 0, 0, 0, 0, 0xa5, 0xb7,
            ]);
        } else {
            data.extend([0x81, 0, 1, 0xc3]);
            data.resize(497, 0);
            data.extend([
                0xff, 0xf8, 0xc9, 0x18, 0, 0xc2, 0, 0, 0, 0, 0, 0, 0xb8, 0xee,
            ]);
            data.extend([
                0xff, 0xf8, 0xc9, 0x18, 1, 0xc5, 0, 0, 0, 0, 0, 0, 0x2f, 0x9b,
            ]);
        }
        data
    }

    #[test]
    fn alternating_flac_readers_keep_their_own_lookahead() {
        let a = silence(false);
        let b = silence(true);
        let files = [("A       FLA", &a), ("B       FLA", &b)].map(|(short, data)| FileSpec {
            short,
            name: "",
            long: false,
            data,
        });
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let mut files = [
                volume.open_file("A.FLA").await.expect("A"),
                volume.open_file("B.FLA").await.expect("B"),
            ];
            let mut streams = [None, None];
            let mut codec = decoder();
            let mut packet = [0; LIMIT + 2];
            let mut pcm = [[1; BLOCK]; 2];
            for pass in 0..3 {
                for (index, file) in files.iter_mut().enumerate() {
                    packet.fill(0xaa);
                    let frame = read_frame(
                        &mut volume,
                        file,
                        &mut packet,
                        &mut codec,
                        &mut streams[index],
                        &mut None,
                        &mut pcm,
                    )
                    .await
                    .expect("read");
                    let stream = streams[index].as_ref().expect("FLAC");
                    assert_eq!(stream.rate48, index == 1);
                    if pass < 2 {
                        assert!(matches!(frame, Outcome::Frame(4096)));
                        assert!(pcm.iter().all(|p| p[..4096].iter().all(|s| *s == 0)));
                    } else {
                        assert!(matches!(frame, Outcome::End));
                    }
                }
            }
        });
    }

    #[test]
    fn partial_flac_block_and_fastest_48k_window() {
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        let mut pcm = [[i32::MAX; BLOCK]; 2];
        pcm[0][0] = i32::MIN;
        pcm[1][0] = i32::MIN;
        publish(&pcm, 157, true, &pipe, 0, |_| {});
        let mut d = Controls::new().decks[0];
        d.usb = true;
        d.usb_audio = State::Ready;
        d.playing = true;
        d.pitch = 80;
        d.bend = 40;
        let mut out = Window::SILENT;
        access(&pipe, |q| {
            assert_eq!(q.len, 157);
            assert_eq!(q.pcm[0], i16::MIN);
            assert_eq!(q.pcm[156], i16::MAX);
            q.rate48 = true;
            q.phase = 65535;
            q.consumed = 47999;
            q.pull(d, &mut out);
        });
        assert_eq!(out.step, 79859);
        assert_eq!(out.seconds, 1);
        let mut samples = [wavegraph_core::sample::I24::default(); OUTPUT_FRAMES];
        out.render(&mut samples);
        assert!(samples[127].inner() > 0);
    }

    #[test]
    fn pause_wrap_starvation_and_last_right_tap() {
        let mut d = Controls::new().decks[0];
        d.usb = true;
        d.usb_audio = State::Ready;
        d.pitch = 80;
        d.bend = 40;
        let mut queue = Queue::new();
        let mut out = Window::SILENT;
        queue.first = CAPACITY - 17;
        queue.phase = 65535;
        queue.append(&[i16::MIN; 144]);
        queue.pull(d, &mut out);
        assert!(!out.active() && !out.starved);
        d.playing = true;
        queue.pull(d, &mut out);
        assert!(out.starved && !out.active());
        assert_eq!((queue.len, queue.consumed, queue.phase), (144, 0, 65535));

        // The 145th sample crosses the ring boundary and completes
        // the interpolation window for the fastest 44.1 kHz transport.
        queue.append(&[i16::MIN]);
        queue.pull(d, &mut out);
        let mut samples = [wavegraph_core::sample::I24::default(); OUTPUT_FRAMES];
        out.render(&mut samples);
        assert!(samples.iter().all(|s| s.inner() == -8388608));
        assert_eq!(queue.consumed, 144);
        assert_eq!(queue.len, 1);

        queue.eof = true;
        queue.pull(d, &mut out);
        out.render(&mut samples);
        assert!(samples[0].inner() < 0);
        assert!(samples[1..].iter().all(|s| s.inner() == 0));
        assert_eq!(queue.len, 0);
        assert!(!out.starved);
    }

    #[test]
    fn decoded_strip_reaches_mixer_and_stalls_count_separately() {
        use crate::audio::{Block, Mixer, Storage};
        use wavegraph_fm1_core::{AudioBlock, Render};

        // A constant full-scale test vector exposes wrap on conversion.
        // Clamp after folding to mono, then pass the result through the
        // same gain ramp and output block used by the hardware.
        let pipe = Mutex::new(RefCell::new(Queue::new()));
        let pcm = [[1.0_f32.to_bits().cast_signed(); BLOCK]; 2];
        publish(&pcm, FRAME, false, &pipe, 0, |_| {});
        let mut mixer = Mixer::new(Box::leak(Box::new([Storage::new(), Storage::new()])));
        let mut block = Block::new();
        block.settings[0].usb = true;
        block.settings[0].usb_audio = State::Ready;
        block.settings[0].playing = true;
        access(&pipe, |q| q.pull(block.settings[0], &mut block.usb[0]));
        mixer.render(0, &mut block);
        let mut output = [[0; 2]; OUTPUT_FRAMES];
        block.write(&mut output);
        let [left, right] = output[OUTPUT_FRAMES - 1];
        assert!(left > right && right > 0);
        assert_eq!(block.status.starvation, 0);

        access(&pipe, Queue::reset);
        access(&pipe, |q| q.pull(block.settings[0], &mut block.usb[0]));
        mixer.render(128, &mut block);
        assert_eq!(block.status.starvation, 1);
        assert_eq!(block.status.xruns, 0);
    }

    #[test]
    fn independent_fat_cursors_prime_rewind_drain_and_reject_bad_input() {
        // A Layer III frame with zero granule lengths decodes to silence.
        // Cross multiple sectors, a padding change, and a bitrate change.
        let mut data = b"ID3\x04\0\0\0\0\0\x02\0\0".to_vec();
        for (byte, len) in [(0x90, 417), (0x92, 418), (0xa0, 522)] {
            let at = data.len();
            data.resize(at + len, 0);
            data[at..at + 4].copy_from_slice(&[0xff, 0xfb, byte, 0]);
        }
        let good = silence(false);
        let mut bad_crc = good.clone();
        bad_crc[509] ^= 1;
        let mut too_big = good.clone();
        too_big[10] = 0x20;
        let mut too_fast = good.clone();
        too_fast[18..20].copy_from_slice(&[0x17, 0x70]);
        let files = [
            FileSpec {
                short: "VALID   FLA",
                name: "",
                long: false,
                data: &good,
            },
            FileSpec {
                short: "CRC     FLA",
                name: "",
                long: false,
                data: &bad_crc,
            },
            FileSpec {
                short: "BLOCK   FLA",
                name: "",
                long: false,
                data: &too_big,
            },
            FileSpec {
                short: "RATE    FLA",
                name: "",
                long: false,
                data: &too_fast,
            },
            FileSpec {
                short: "TRACK   MP3",
                name: "",
                long: false,
                data: &data,
            },
            FileSpec {
                short: "BAD     MP3",
                name: "",
                long: false,
                data: b"RIFF1234WAVE",
            },
            FileSpec {
                short: "LOSSLESSMP3",
                name: "",
                long: false,
                data: b"fLaC",
            },
            FileSpec {
                short: "RATE    MP3",
                name: "",
                long: false,
                data: &[0xff, 0xfb, 0x94, 0],
            },
            FileSpec {
                short: "MONO    MP3",
                name: "",
                long: false,
                data: &[0xff, 0xfb, 0x90, 0xc0],
            },
            FileSpec {
                short: "SHORT   MP3",
                name: "",
                long: false,
                data: &data[..30],
            },
        ];
        embassy_futures::block_on(async {
            let mut volume = Volume::mount(RamCard::new(fat32_image(false, &files)))
                .await
                .expect("mount");
            let file = volume.open_file("TRACK.MP3").await.expect("track");
            let mut a = decoder();
            let mut b = decoder();
            let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
            let [mut first, mut second] = [const { Estimate::EMPTY }; 2];
            let mut player = Player {
                readers: [
                    Reader::new(&mut a, &pipes[0], &mut first),
                    Reader::new(&mut b, &pipes[1], &mut second),
                ],
                pcm: &mut [[1; BLOCK]; 2],
                packet: &mut [0; LIMIT + 2],
                next: 0,
            };
            let mut controls = Controls::new();
            for i in 0..2 {
                assert!(controls.load_usb(i));
                player.install(i, file, controls.decks[i].cue, true);
            }
            for _ in 0..8 {
                player
                    .pump(&mut volume, &mut |f| f(&mut controls))
                    .await
                    .expect("prime");
            }
            for (pipe, deck) in pipes.iter().zip(&controls.decks) {
                assert_eq!(deck.usb_audio, State::Ready);
                access(pipe, |q| {
                    assert!(q.eof);
                    assert_eq!(q.len, 3 * FRAME);
                    assert!(q.pcm[..q.len].iter().all(|s| *s == 0));
                });
            }

            controls.decks[0].playing = true;
            let mut out = Window::SILENT;
            for _ in 0..28 {
                access(&pipes[0], |q| q.pull(controls.decks[0], &mut out));
            }
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("end");
            assert!(!controls.decks[0].playing);
            assert_eq!(controls.decks[0].usb_audio, State::Loading);
            player
                .pump(&mut volume, &mut |f| f(&mut controls))
                .await
                .expect("rewind");
            assert_eq!(access(&pipes[0], |q| q.len), FRAME);
            assert_eq!(access(&pipes[1], |q| q.len), 3 * FRAME);

            controls.decks[1].playing = true;
            let flac = volume.open_file("VALID.FLA").await.expect("FLAC");
            assert!(controls.load_usb(0));
            access(&pipes[0], |q| q.trace.overview[12] = 255);
            player.install(0, flac, controls.decks[0].cue, true);
            assert_eq!(access(&pipes[0], |q| q.trace.overview[12]), 0);
            for _ in 0..2 {
                player
                    .pump(&mut volume, &mut |f| f(&mut controls))
                    .await
                    .expect("FLAC beside MP3");
            }
            assert_eq!(controls.decks[0].usb_audio, State::Ready);
            assert_eq!(access(&pipes[0], |q| q.len), CAPACITY);
            assert_eq!(access(&pipes[0], |q| q.trace.frames), 8192);
            access(&pipes[0], |q| {
                assert_eq!(q.trace.cursor(), 0);
                q.trace.head = 4096 / 64;
                assert_eq!(q.trace.cursor(), 117);
            });
            assert_eq!(access(&pipes[1], |q| q.len), 3 * FRAME);
            for (name, state) in [
                ("CRC.FLA", State::Failed),
                ("BLOCK.FLA", State::Unsupported(Format::Block)),
                ("RATE.FLA", State::Unsupported(Format::FlacRate)),
                ("BAD.MP3", State::Failed),
                ("LOSSLESS.MP3", State::Failed),
                ("RATE.MP3", State::Unsupported(Format::Mp3Rate)),
                ("MONO.MP3", State::Unsupported(Format::Channels)),
                ("SHORT.MP3", State::Failed),
            ] {
                let bad = volume.open_file(name).await.expect("fixture");
                assert!(controls.load_usb(0));
                player.install(0, bad, controls.decks[0].cue, true);
                player
                    .pump(&mut volume, &mut |f| f(&mut controls))
                    .await
                    .expect("handle bad stream");
                assert_eq!(controls.decks[0].usb_audio, state);
                assert!(controls.decks[1].playing);
            }
            controls.clear_usb();
            player.clear();
            assert!(player.readers.iter().all(|r| r.start.is_none()));
            assert!(pipes.iter().all(|pipe| access(pipe, |q| q.len) == 0));
        });
    }
}
