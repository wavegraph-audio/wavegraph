//! FFmpeg/libvorbis quality 3, 44.1 kHz stereo. Left impulses are +0.7
//! at frame 0 modulo 379, right impulses are -0.8 at frame 11 modulo 241.
//! Each identification, setup, and audio packet has a u16 LE length prefix.
//! The reference contains the first 384 stereo frames decoded by FFmpeg.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Compare normalized samples in PCM16 units."
)]

use wavegraph_codec::{Error, Result, dsp::complex::Complex};
use wavegraph_vorbis::{
    VorbisBook, VorbisBufferSizes, VorbisFrameDecoder, VorbisSetupStorage, VorbisWorkspace,
};

fn packet<'a>(data: &mut &'a [u8]) -> Result<&'a [u8]> {
    let (len, rest) = data.split_first_chunk().ok_or(Error::UnexpectedEof)?;
    let (packet, tail) = rest
        .split_at_checked(usize::from(u16::from_le_bytes(*len)))
        .ok_or(Error::UnexpectedEof)?;
    *data = tail;
    Ok(packet)
}

fn compare(decoder: &mut VorbisFrameDecoder<'_, 4>, mut data: &[u8]) -> Result<()> {
    let mut reference = include_bytes!("data/reference.s16le")
        .as_chunks::<4>()
        .0
        .iter();
    let mut left = [0.; 128];
    let mut right = [0.; 128];
    assert_eq!(decoder.spec().channels, 2);
    assert_eq!(decoder.spec().rate, 44100);
    let first = packet(&mut data)?;
    assert_eq!(decoder.block_size(first[0])?, 256);
    assert_eq!(decoder.decode_into(first, &mut [&mut left, &mut right])?, 0);
    while !data.is_empty() {
        let next = packet(&mut data)?;
        assert!(matches!(
            decoder.decode_into(next, &mut [&mut left]),
            Err(Error::LimitError(_))
        ));
        assert_eq!(
            decoder.decode_into(next, &mut [&mut left, &mut right])?,
            128
        );
        for (&l, &r) in left.iter().zip(&right) {
            let &[a, b, c, d] = reference.next().ok_or(Error::UnexpectedEof)?;
            for (sample, bytes) in [(l, [a, b]), (r, [c, d])] {
                let expected = f32::from(i16::from_le_bytes(bytes));
                assert!(
                    (sample * 32768. - expected).abs() <= 1.0,
                    "{sample} vs {expected}"
                );
            }
        }
    }
    assert_eq!(reference.len(), 0);
    Ok(())
}

#[test]
fn caller_owned_storage_and_seek() -> Result<()> {
    let mut data = include_bytes!("data/impulses.bin").as_slice();
    let ident = packet(&mut data)?;
    let setup_packet = packet(&mut data)?;
    let sizes = VorbisBufferSizes::parse(ident)?;
    let (books, nodes) = VorbisBook::storage_requirements(setup_packet)?;
    let workspace = VorbisWorkspace {
        setup: &mut VorbisSetupStorage::<4>::new(),
        books: &mut vec![VorbisBook::EMPTY; books],
        nodes: &mut vec![[0; 2]; nodes],
        samples: &mut vec![0.; sizes.samples],
        transform: &mut vec![Complex::default(); sizes.transform],
        partitions: &mut vec![0; sizes.partitions],
    };
    let mut decoder = VorbisFrameDecoder::try_new(ident, setup_packet, workspace)?;
    compare(&mut decoder, data)?;
    decoder.reset();
    compare(&mut decoder, data)?;
    #[cfg(feature = "alloc")]
    compare(
        &mut VorbisFrameDecoder::try_new_owned(ident, setup_packet)?,
        data,
    )?;
    Ok(())
}

#[test]
fn short_or_inconsistent_headers() -> Result<()> {
    let mut data = include_bytes!("data/impulses.bin").as_slice();
    let mut ident = packet(&mut data)?.to_vec();
    let setup = packet(&mut data)?;
    assert!(VorbisBufferSizes::parse(&ident[..29]).is_err());
    ident[28] = 0x69;
    assert!(VorbisBufferSizes::parse(&ident).is_err());
    assert!(VorbisBook::storage_requirements(&setup[..16]).is_err());
    Ok(())
}

#[test]
fn failed_fft_does_not_advance_either_overlap() -> Result<()> {
    use wavegraph_codec::dsp::{ForwardFft, TransformError, mdct::DecodeError};

    struct FailRight(u8);
    impl ForwardFft for FailRight {
        type Error = u8;

        fn supports(&self, len: usize) -> bool {
            matches!(len, 64 | 512)
        }

        fn forward(&mut self, block: &mut [Complex<f32>]) -> core::result::Result<(), u8> {
            self.0 += 1;
            block.fill(Complex::new(1.0, 0.5));
            if self.0 == 2 { Err(self.0) } else { Ok(()) }
        }
    }

    let mut data = include_bytes!("data/impulses.bin").as_slice();
    let ident = packet(&mut data)?;
    let setup = packet(&mut data)?;
    let sizes = VorbisBufferSizes::parse(ident)?;
    let (books, nodes) = VorbisBook::storage_requirements(setup)?;
    let work = VorbisWorkspace {
        setup: &mut VorbisSetupStorage::<4>::new(),
        books: &mut vec![VorbisBook::EMPTY; books],
        nodes: &mut vec![[0; 2]; nodes],
        samples: &mut vec![0.; sizes.samples],
        transform: &mut vec![Complex::default(); sizes.transform],
        partitions: &mut vec![0; sizes.partitions],
    };
    let mut decoder = VorbisFrameDecoder::try_new(ident, setup, work)?;
    let [mut left, mut right] = [[1.; 128]; 2];
    let mut stream = data;
    let first = packet(&mut stream)?;
    assert_eq!(
        decoder.decode_into_with_fft(first, &mut [&mut left, &mut right], &mut FailRight(0)),
        Err(DecodeError::Transform(TransformError::Backend(2)))
    );
    assert_eq!([left, right], [[1.; 128]; 2]);
    compare(&mut decoder, data)
}
