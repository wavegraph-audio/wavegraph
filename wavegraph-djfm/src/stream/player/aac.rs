//! Read one AAC-LC access unit per CPU0 turn. The software IMDCT
//! shares scratch with the other decoders. CPU1 keeps the FFT peripheral.

use super::{BLOCK, Format, Outcome, Packet, Planes, Workspace};
use fm1_fat32::{BlockDevice, Error, File, Volume};
use wavegraph_aac::{AacScratch, AacStreamDecoder};

mod m4a;

const SAMPLES: usize = 1024;
const _: () = assert!(SAMPLES + 3072 <= BLOCK);

pub(super) struct Stream {
    decoder: AacStreamDecoder,
    movie: Option<m4a::Track>,
    sizes: m4a::Sizes,
}

impl Stream {
    pub(super) fn rate(&self) -> u32 {
        self.decoder.spec().rate
    }

    pub(super) fn is_mp4(&self) -> bool {
        self.movie.is_some()
    }

    pub(super) fn remaining(&self) -> Option<u64> {
        self.movie.as_ref().map(m4a::Track::remaining)
    }

    pub(super) fn restart(&mut self, frame: u32) {
        self.decoder.reset();
        if let Some(track) = &mut self.movie {
            track.restart(frame);
        }
    }

    fn decode(&mut self, payload: &[u8], pcm: &mut Planes) -> Outcome {
        // Each plane has 4608 words. Keep its first 1024 for the PCM
        // that publish() reads. Both spectra fit in the left tail and
        // the entire shared IMDCT workspace fits in the right tail.
        let [left, right] = pcm;
        let (l, bins) = left.split_at_mut(SAMPLES);
        let (r, work) = right.split_at_mut(SAMPLES);
        let mut output = [l, r].map(bytemuck::cast_slice_mut);
        let bins = bytemuck::cast_slice_mut::<_, f32>(bins)
            .as_chunks_mut::<SAMPLES>()
            .0;
        let work = bytemuck::cast_slice_mut::<_, f32>(work);
        let (pcm, fft) = work.split_at_mut(2048);
        let mut scratch = AacScratch {
            spectra: bins.first_chunk_mut().expect("two spectra"),
            pcm: pcm.try_into().expect("IMDCT output"),
            work: bytemuck::cast_slice_mut(fft)
                .first_chunk_mut()
                .expect("FFT"),
        };
        match self
            .decoder
            .decode_with_scratch(payload, &mut output, &mut scratch)
        {
            Ok(SAMPLES) => Outcome::Frame(SAMPLES),
            _ => Outcome::Failed,
        }
    }

    pub(super) async fn next_mp4<D: BlockDevice>(
        &mut self,
        volume: &mut Volume<D>,
        file: &mut File,
        packet: &mut Packet,
        pcm: &mut Planes,
    ) -> Result<Outcome, Error<D::Error>> {
        let Some(track) = &mut self.movie else {
            return Ok(Outcome::Failed);
        };
        let Some(n) = track.read(volume, file, packet, &mut self.sizes).await? else {
            return Ok(Outcome::End);
        };
        Ok(self.decode(&packet[..n], pcm))
    }
}

// Keep construction of the large overlap arrays out of the async state.
#[inline(never)]
fn configure(codec: &mut Workspace, rate: u32, movie: Option<m4a::Track>) {
    let decoder = AacStreamDecoder::from_adts(rate, 2).expect("validated stereo AAC-LC rate");
    *codec = Workspace::Aac(Stream {
        decoder,
        movie,
        sizes: m4a::Sizes::EMPTY,
    });
}

pub(super) async fn mp4<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    packet: &mut Packet,
    pcm: &mut Planes,
    codec: &mut Workspace,
) -> Result<Outcome, Error<D::Error>> {
    if volume.read_file(file, &mut packet[4..8]).await? != 4 || &packet[4..8] != b"ftyp" {
        return Ok(Outcome::Unsupported(Format::Other));
    }
    let Some((rate, track)) = m4a::open(volume, file, packet).await? else {
        return Ok(Outcome::Unsupported(Format::Aac));
    };
    if super::clock(rate).is_none() {
        return Ok(Outcome::Unsupported(Format::Rate(rate)));
    }
    configure(codec, rate, Some(track));
    let Workspace::Aac(aac) = codec else {
        return Ok(Outcome::Failed);
    };
    aac.next_mp4(volume, file, packet, pcm).await
}

#[derive(Debug, Eq, PartialEq)]
struct Header {
    rate: u32,
    skip: usize,
    bytes: usize,
}

impl Header {
    // ISO/IEC 13818-7, adts_fixed_header() and adts_variable_header().
    // Accept either MPEG ID, Layer 00, LC profile, one stereo raw_data_block.
    // The 13-bit length counts the seven header bytes and optional CRC.
    fn parse(h: &[u8; 7]) -> Result<Self, Format> {
        if h[0] != 0xff || h[1] & 0xf6 != 0xf0 || h[2] >> 6 != 1 || h[6] & 3 != 0 {
            return Err(Format::Aac);
        }
        // ADTS carries a frequency index. Unlike AudioSpecificConfig
        // there is no explicit frequency after index 15 in this header.
        const RATES: [u32; 13] = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000, 7_350,
        ];
        let index = usize::from((h[2] >> 2) & 15);
        let rate = *RATES.get(index).ok_or(Format::Rate(0))?;
        if super::clock(rate).is_none() {
            return Err(Format::Rate(rate));
        }
        if ((h[2] & 1) << 2 | (h[3] >> 6)) != 2 {
            return Err(Format::Channels);
        }
        let skip = if h[1] & 1 == 0 { 9 } else { 7 };
        let bytes =
            (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
        if bytes <= skip {
            return Err(Format::Aac);
        }
        Ok(Self { rate, skip, bytes })
    }
}

pub(super) async fn adts<D: BlockDevice>(
    volume: &mut Volume<D>,
    file: &mut File,
    packet: &mut Packet,
    pcm: &mut Planes,
    codec: &mut Workspace,
) -> Result<Outcome, Error<D::Error>> {
    if volume.read_file(file, &mut packet[4..7]).await? != 3 {
        return Ok(Outcome::Failed);
    }
    let h = match Header::parse(packet.first_chunk().expect("ADTS header")) {
        Ok(header) => header,
        Err(reason) => return Ok(Outcome::Unsupported(reason)),
    };
    let rest = &mut packet[7..h.bytes];
    if volume.read_file(file, rest).await? != rest.len() {
        return Ok(Outcome::Failed);
    }
    if matches!(codec, Workspace::Mp3(_)) {
        configure(codec, h.rate, None);
    }
    let Workspace::Aac(aac) = codec else {
        return Ok(Outcome::Failed);
    };
    if aac.rate() != h.rate {
        // Both clocks are supported, but the stream changed mid-track.
        return Ok(Outcome::Unsupported(Format::Aac));
    }
    Ok(aac.decode(&packet[h.skip..h.bytes], pcm))
}

#[cfg(test)]
pub(super) const FIXTURE: &[u8] =
    include_bytes!("../../../../codecs/wavegraph-aac/tests/data/stereo.aac");

#[cfg(test)]
pub(super) fn test_movie() -> Vec<u8> {
    tests::movie(2)
}

#[cfg(test)]
mod tests;
