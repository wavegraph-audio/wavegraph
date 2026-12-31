//! FFmpeg/libvorbis quality 3, 44.1 kHz stereo. Left impulses are +0.7
//! at frame 0 modulo 379, right impulses are -0.8 at frame 11 modulo 241.
//! Each identification, setup, and audio packet has a u16 LE length prefix.
//! The reference contains the first 384 stereo frames decoded by FFmpeg.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Compare normalized samples in PCM16 units."
)]

use wavegraph_codec::{
    Error, Result,
    dsp::{ForwardFft, TransformError, complex::Complex, mdct::DecodeError},
};
use wavegraph_vorbis::{
    VorbisBook, VorbisBufferSizes, VorbisFrameDecoder, VorbisScratch, VorbisSetupStorage,
    VorbisStreamDecoder, VorbisWorkspace,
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
        samples: &mut vec![f32::NAN; sizes.samples],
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
fn preflight_checks_the_symbol_index() -> Result<()> {
    // One scalar book, dimension 1, with 32,768 slots. Ordered and
    // dense books must use the last slot, so no lengths are needed
    // to reject them. The last slot would encode an empty tree edge.
    let mut setup = b"\x05vorbis\x00BCV\x01\x00\x00\x80\x00".to_vec();
    for flags in [1, 0] {
        setup.push(flags);
        assert!(matches!(
            VorbisBook::storage_requirements(&setup),
            Err(Error::LimitError(_))
        ));
        setup.pop();
    }

    // For a sparse book, the two flags put slot 32,766 at bit 32,768.
    // Give it a one-bit code and leave the last slot unused. Moving the
    // same code one slot to the right keeps the count but breaks the tree.
    let start = setup.len();
    setup.resize(start + 4098, 0);
    setup[start] = 2;
    setup[start + 4096] = 1;
    assert_eq!(VorbisBook::storage_requirements(&setup)?, (1, 1));
    setup[start + 4096] = 2;
    assert!(matches!(
        VorbisBook::storage_requirements(&setup),
        Err(Error::LimitError(_))
    ));
    Ok(())
}

#[test]
fn codebooks_share_one_storage_budget() -> Result<()> {
    // An ordered scalar book with zero 13-bit and 16,384 14-bit
    // codewords. Both counts occupy 15 bits. The complete tree needs
    // 16,383 nodes, but preflight only has to read the two runs.
    let book = b"BCV\x01\x00\x00\x40\x00\x19\x00\x00\x00\x08";
    let mut setup = b"\x05vorbis\xfe".to_vec();
    setup.extend_from_slice(&book.repeat(255));
    assert_eq!(
        VorbisBook::storage_requirements(&setup)?,
        (255, 255 * 16_383)
    );

    // The trees and descriptors fit. Retaining the prefix tables too
    // would exceed the owned budget, before any vectors are expanded.
    #[cfg(feature = "alloc")]
    {
        let mut data = include_bytes!("data/impulses.bin").as_slice();
        let ident = packet(&mut data)?;
        assert!(matches!(
            VorbisFrameDecoder::<4>::try_new_owned(ident, &setup),
            Err(Error::LimitError(_))
        ));
    }

    // At 256 books the nodes alone fit by 1 KiB. Including the
    // descriptors must take even the borrowed workspace over budget.
    setup[7] = 255;
    setup.extend_from_slice(book);
    assert!(matches!(
        VorbisBook::storage_requirements(&setup),
        Err(Error::LimitError(_))
    ));
    Ok(())
}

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

#[test]
fn failed_fft_does_not_advance_either_overlap() -> Result<()> {
    let mut data = include_bytes!("data/impulses.bin").as_slice();
    let ident = packet(&mut data)?;
    let setup = packet(&mut data)?;
    let sizes = VorbisBufferSizes::parse(ident)?;
    let (books, nodes) = VorbisBook::storage_requirements(setup)?;
    let work = VorbisWorkspace {
        setup: &mut VorbisSetupStorage::<4>::new(),
        books: &mut vec![VorbisBook::EMPTY; books],
        nodes: &mut vec![[0; 2]; nodes],
        samples: &mut vec![f32::NAN; sizes.samples],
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
    compare(&mut decoder, data)?;

    // Repeat after a successful seed. A failed right transform must
    // leave the live left overlap intact for a software retry.
    decoder.reset();
    decoder.decode_into(first, &mut [&mut left, &mut right])?;
    let second = packet(&mut stream)?;
    left.fill(1.0);
    right.fill(-1.0);
    assert_eq!(
        decoder.decode_into_with_fft(second, &mut [&mut left, &mut right], &mut FailRight(0)),
        Err(DecodeError::Transform(TransformError::Backend(2)))
    );
    assert_eq!(left, [1.0; 128]);
    assert_eq!(right, [-1.0; 128]);
    decoder.decode_into(second, &mut [&mut left, &mut right])?;
    decoder.reset();
    let [mut l, mut r] = [[0.0; 128]; 2];
    decoder.decode_into(first, &mut [&mut l, &mut r])?;
    decoder.decode_into(second, &mut [&mut l, &mut r])?;
    assert_eq!(left.map(f32::to_bits), l.map(f32::to_bits));
    assert_eq!(right.map(f32::to_bits), r.map(f32::to_bits));
    Ok(())
}

#[test]
fn exact_workspace_budget() -> Result<()> {
    let mut data = include_bytes!("data/impulses.bin").as_slice();
    let mut ident = packet(&mut data)?.to_vec();
    let setup = packet(&mut data)?;
    let sizes = VorbisBufferSizes::parse(&ident)?;
    // Stereo, 256/2048. The window, sample, transform, and partition
    // arrays together fit in 45 KiB, independent of the codebooks.
    assert_eq!(sizes.samples, 8320);
    assert_eq!(
        sizes.samples * 4 + sizes.transform * 8 + sizes.partitions,
        45 * 1024
    );

    let (books, nodes) = VorbisBook::storage_requirements(setup)?;
    let mut samples = vec![f32::NAN; sizes.samples + 1];
    for len in [sizes.samples - 1, sizes.samples + 1] {
        let work = VorbisWorkspace {
            setup: &mut VorbisSetupStorage::<4>::new(),
            books: &mut vec![VorbisBook::EMPTY; books],
            nodes: &mut vec![[0; 2]; nodes],
            samples: &mut samples[..len],
            transform: &mut vec![Complex::default(); sizes.transform],
            partitions: &mut vec![0; sizes.partitions],
        };
        let decoder = VorbisFrameDecoder::try_new(&ident, setup, work);
        if len < sizes.samples {
            assert!(matches!(decoder, Err(Error::LimitError(_))));
        } else {
            let mut decoder = decoder?;
            decoder.reset();
            compare(&mut decoder, data)?;
        }
    }
    assert!(samples[sizes.samples].is_nan());

    // One maximum-sized mono block, with equal window sizes.
    ident[11] = 1;
    ident[28] = 0xdd;
    assert_eq!(VorbisBufferSizes::parse(&ident)?.samples, 8192 + 7 * 2048);
    Ok(())
}

#[test]
fn two_decks_share_dirty_scratch() -> Result<()> {
    fn traits<T: Send + Sync>() {}
    traits::<VorbisStreamDecoder<'static, 4>>();
    traits::<VorbisFrameDecoder<'static, 4>>();

    let mut data = include_bytes!("data/impulses.bin").as_slice();
    let id = packet(&mut data)?;
    let headers = packet(&mut data)?;
    let (resident, temp) = VorbisBufferSizes::parse_split(id)?;
    let bytes = |s: VorbisBufferSizes| 4 * s.samples + 8 * s.transform + s.partitions;
    assert_eq!((bytes(resident), bytes(temp)), (15 * 1024, 30 * 1024));
    let (books, nodes) = VorbisBook::storage_requirements(headers)?;
    let mut storage = [(); 2].map(|_| {
        (
            VorbisSetupStorage::<4>::new(),
            vec![VorbisBook::EMPTY; books],
            vec![[0; 2]; nodes],
            vec![f32::NAN; resident.samples],
            vec![Complex::default(); resident.transform],
        )
    });
    let [one, two] = storage
        .each_mut()
        .map(|(setup, books, nodes, samples, transform)| {
            VorbisStreamDecoder::try_new(
                id,
                headers,
                VorbisWorkspace {
                    setup,
                    books,
                    nodes,
                    samples,
                    transform,
                    partitions: &mut [],
                },
            )
        });
    let (mut a, mut b) = (one?, two?);
    assert_eq!(a.spec().channels, 2);
    assert_eq!(a.max_frames(), resident.frames);
    let mut scratch = VorbisScratch {
        samples: &mut vec![f32::NAN; temp.samples],
        transform: &mut vec![Complex::new(f32::NAN, f32::NAN); temp.transform],
        partitions: &mut vec![255; temp.partitions],
    };
    let [mut l, mut r] = [[0.0; 128]; 2];
    let first = packet(&mut data)?;
    let next = packet(&mut data)?;
    assert_eq!(a.block_size(first[0])?, 256);
    assert_eq!(
        a.decode_with_scratch(first, &mut [&mut l, &mut r], &mut scratch)?,
        0
    );

    // Stagger the streams. B has already decoded the second packet
    // when A retries it after a capacity error and a right FFT failure.
    b.decode_with_scratch(first, &mut [&mut l, &mut r], &mut scratch)?;
    let [mut x, mut y] = [[0.0; 128]; 2];
    assert_eq!(
        b.decode_with_scratch(next, &mut [&mut x, &mut y], &mut scratch)?,
        128
    );
    l.fill(1.0);
    r.fill(2.0);
    for (s, t, p) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
        let mut short = VorbisScratch {
            samples: &mut scratch.samples[s..],
            transform: &mut scratch.transform[t..],
            partitions: &mut scratch.partitions[p..],
        };
        assert!(matches!(
            a.decode_with_scratch(next, &mut [&mut l, &mut r], &mut short),
            Err(Error::LimitError(_))
        ));
    }
    assert_eq!(
        a.decode_with_scratch_and_fft(next, &mut [&mut l, &mut r], &mut scratch, &mut FailRight(0)),
        Err(DecodeError::Transform(TransformError::Backend(2)))
    );
    assert_eq!([l, r], [[1.0; 128], [2.0; 128]]);
    b.reset();
    scratch.samples.fill(f32::NAN);
    scratch.transform.fill(Complex::new(f32::NAN, f32::NAN));
    scratch.partitions.fill(255);
    assert_eq!(
        a.decode_with_scratch(next, &mut [&mut l, &mut r], &mut scratch)?,
        128
    );
    assert_eq!(l.map(f32::to_bits), x.map(f32::to_bits));
    assert_eq!(r.map(f32::to_bits), y.map(f32::to_bits));
    Ok(())
}
