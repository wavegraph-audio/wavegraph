//! Pump a mixed-rate pair at a fixed source consumption ratio. This
//! exercises the reader, queue and deck picker. It does not time a DAC.
use super::*;
use crate::stream::PcmDemand;
use core::cell::Cell;
pub(crate) const TURNS: usize = 147 + 160;
pub(crate) const PACKETS: usize = 168;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Track {
    Aiff(u16),
    Wav,
    Flac,
    Mp3,
}

impl Track {
    pub(crate) fn sample(self, index: usize, deck: usize) -> [i16; 2] {
        let [a, b, ..] = index.to_le_bytes();
        let n = i16::from_le_bytes([a, b]) ^ if deck == 0 { 0x3442 } else { 0x739a };
        match self {
            Self::Mp3 => [0; 2],
            Self::Flac => [n, 0],
            Self::Aiff(_) | Self::Wav => [n, n.rotate_left(5)],
        }
    }
}

pub(crate) async fn play<D: BlockDevice<Error = core::convert::Infallible>>(
    volume: &mut Volume<D>,
    files: [File; 2],
    demand: Option<&Cell<Option<PcmDemand>>>,
    tracks: [Track; 2],
) -> [usize; 2] {
    let pipes = [const { Mutex::new(RefCell::new(Queue::new())) }; 2];
    let [mut a, mut b] = [decoder(), decoder()];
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
    let mut controls = Controls::new();
    for i in [1, 0] {
        assert!(controls.load_usb(i));
        player.install(i, files[i], controls.decks[i].cue, [false; 2]);
    }
    let mut seen = [0; 2];
    for turn in 0..TURNS + 6 {
        if turn == 6 {
            assert_eq!(seen, [PREROLL; 2]);
            for d in &mut controls.decks {
                d.playing = true;
            }
        }
        assert!(
            player
                .pump_with_demand(volume, &mut |f| f(&mut controls), demand)
                .await
                .expect("frame")
        );
        if let Some(d) = demand {
            assert_eq!(d.get(), None);
        }
        let mut count = 0;
        for (i, pipe) in pipes.iter().enumerate() {
            access(pipe, |q| {
                let end = q.producer() as usize;
                count += end - seen[i];
                for j in seen[i]..end {
                    let expected = tracks[i].sample(j, i);
                    assert_eq!(
                        q.pcm[(q.first + j - q.consumed as usize) % CAPACITY],
                        expected,
                        "deck {i}, frame {j}"
                    );
                }
                seen[i] = end;
                if turn >= 6 {
                    assert_eq!(q.trace.rate48, i == 1);
                    let target = (turn - 5) * FRAME * [147, 160][i] / TURNS;
                    assert!(target <= end);
                    q.advance_to(u32::try_from(target).expect("short recording"));
                }
            });
        }
        assert_eq!(count, FRAME);
    }
    seen
}
