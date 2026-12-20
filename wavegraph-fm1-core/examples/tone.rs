//! Play a one-node WaveGraph patch on CPU1 with a DAC task on CPU0.
//! On the host, check the same note across two blocks without a board.
#![allow(
    missing_docs,
    reason = "RTICX generates public task traits and initializers."
)]
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {
    use wavegraph_fm1_core::{AudioBlock, OUTPUT_FRAMES, Render};

    // Run the same oscillator and mono-to-stereo conversion without an
    // FM-1. The second block must sustain the note without another key press.
    let mut tone = synth::Tone::new();
    let mut mono = [0; OUTPUT_FRAMES];
    for first_frame in [0, OUTPUT_FRAMES as u64] {
        mono.fill(0);
        tone.render(first_frame, &mut mono);
        let mut stereo = [[0; 2]; OUTPUT_FRAMES];
        mono.write(&mut stereo);

        let peak = mono
            .iter()
            .map(|sample| sample.unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(peak > 0);
        assert!(
            stereo
                .iter()
                .zip(mono)
                .all(|(frame, sample)| *frame == [sample; 2])
        );
        println!("First frame {first_frame}, mono peak {peak} (Q23), stereo OK");
    }
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    wavegraph_fm1_core::peer::download()
}

mod synth {
    use fm1_audio::FRAME_RATE;
    use static_cell::{ConstStaticCell, StaticCell};
    use wavegraph_core::sample::I24;
    use wavegraph_dsp::{
        Event,
        bytecode::{Patch, Program},
        dsp::Software,
    };
    use wavegraph_fm1_core::{OUTPUT_FRAMES, Render};
    use wavegraph_voices::{SubtractiveMessage as Message, SubtractiveVoice, Tuning};

    pub(super) struct Tone(Patch<'static, 'static, Message, I24, 1, SubtractiveVoice<'static>>);

    impl Tone {
        pub(super) fn new() -> Self {
            // Tune to the DAC's exact clock ratio. Keep the voice, the node
            // table, and the decoded program alive after CPU0 leaves init.
            static TUNING: Tuning = Tuning::new(FRAME_RATE.0, FRAME_RATE.1).expect("FM-1 clock");
            static VOICE: ConstStaticCell<SubtractiveVoice<'static>> =
                ConstStaticCell::new(SubtractiveVoice::new(&TUNING));
            static NODES: StaticCell<[&mut SubtractiveVoice<'static>; 1]> = StaticCell::new();
            static PROGRAM: StaticCell<Program<1, 1>> = StaticCell::new();

            // The program describes the wiring. The bytes are version 1,
            // Call (1), object 0, zero signal inputs, and one signal output.
            // Binding supplies the actual oscillator for that object.
            let program =
                PROGRAM.init_with(|| Program::decode(&[1, 1, 0, 0, 1]).expect("tone bytecode"));
            let patch = program
                .bind_nodes(NODES.init([VOICE.take()]))
                .expect("tone ports");
            Self(patch)
        }
    }

    impl Render for Tone {
        type Block = [i32; OUTPUT_FRAMES];

        fn render(&mut self, first_frame: u64, out: &mut Self::Block) {
            // An event's frame is relative to this block. Trigger A4 at
            // offset zero only once so the envelope can sustain across blocks.
            let note = [Event {
                frame: 0,
                port: 0,
                message: Message::NoteOn {
                    note: 69,
                    velocity: 24,
                },
            }];
            let events = if first_frame == 0 { &note[..] } else { &[] };

            // Render one mono bus. The software kernels work on the board
            // and in the emulator. No event leaves this one-node patch.
            let mut buses = [[I24::default(); OUTPUT_FRAMES]; 1];
            self.0
                .render(&mut Software, &mut buses, &[events], |_, event| Err(event))
                .expect("one oscillator");

            // I24 already uses the DAC's signed Q23 scale. CPU0 copies
            // the mono samples to both channels before applying MASTER.
            for (out, sample) in out.iter_mut().zip(buses[0]) {
                *out = sample.inner();
            }
        }
    }
}

#[cfg(target_os = "none")]
#[fm1_rticx::app(dispatchers = [SOFT0])]
mod app {
    use super::synth::Tone;
    use fm1_audio::{MasterLevel, Output};
    use static_cell::ConstStaticCell;
    use wavegraph_fm1_core::{Driver, OUTPUT_FRAMES};

    wavegraph_fm1_core::dsp_worker!(static DSP: Tone);

    #[shared]
    struct Shared {}

    #[init]
    fn init() -> (Shared, TaskInits) {
        // SAFETY: RTICX enters init once on CPU0 with IRQs masked and the
        // board untaken. The reset hook held CPU1 during startup and the
        // linked worker stack has room for the oscillator and its mono bus.
        let (board, startup) = unsafe { DSP.boot() };

        // CPU0 builds Tone once. CPU1 renders its first note before the
        // DMA clock starts. RTICX installs both handles before enabling ALNK0.
        static PCM: ConstStaticCell<[i32; OUTPUT_FRAMES]> =
            ConstStaticCell::new([0; OUTPUT_FRAMES]);
        let (driver, output) = startup
            .start_blocking(board.audio, PCM.take(), Tone::new)
            .expect("start audio");
        (
            Shared {},
            TaskInits {
                audio: Audio { driver, output },
            },
        )
    }

    #[task(binds = ALNK0, priority = 2)]
    struct Audio {
        driver: Driver<[i32; OUTPUT_FRAMES], ()>,
        output: Output,
    }

    impl RticTask for Audio {
        fn exec(&mut self) {
            // Only advance after servicing a DMA half. If CPU1 still owns
            // the block, request leaves it alone until a later interrupt.
            if self
                .driver
                .refill(&mut self.output, MasterLevel::MAX)
                .expect("CPU1 healthy")
                .is_some()
            {
                self.driver.request(|_, host| host.begin_block(|()| Ok(())));
            }
        }
    }
}
