//! CPU0 owns the panel, DAC interrupt, and asynchronous ST7789 transfers.
//! Only the latest state matters to the LCD. A busy SPI bus can coalesce
//! refreshes without ever blocking the audio interrupt.
#![allow(
    missing_docs,
    reason = "RTICX generates the public interrupt entry points."
)]

#[cfg(djfm_hub)]
mod install;

// Evaluate conditional vectors before RTICX generates its task table.
#[cfg_eval]
#[fm1_rticx::app(dispatchers = [SOFT0])]
mod app {
    #[cfg(djfm_hub)]
    use super::install;
    use crate::{
        Status,
        audio::{Block, Mixer, Storage},
        controls::{Controls, PanelLights, PanelRouter},
        screen::{Pixels, Screen, blank},
    };
    use fm1::{
        Cpu0,
        display::{DisplayPort, SpiClock, on_spi1_interrupt},
        panel,
        time::{Timers, cycles},
    };
    use fm1_audio::{MasterLevel, Output, Refill};
    use fm1_controls::{Leds, TapHold};
    use fm1_rticx::{
        rticx::asynchronous::{
            channel::{Receiver, Sender},
            make_channel,
        },
        time::{Clock, Timer5},
    };
    use static_cell::ConstStaticCell;
    use wavegraph_fm1_core::{Driver, peer};

    wavegraph_fm1_core::dsp_worker!(static DSP: Mixer);

    #[shared]
    struct Shared {
        input: (Controls, MasterLevel),
        status: Status,
    }

    #[init]
    fn init() -> (Shared, TaskInits) {
        // SAFETY: RTICX enters once on CPU0 with interrupts masked. The
        // reset hook stopped CPU1 and the board has not been acquired.
        // The link reserves both stacks. The large histories and display
        // surface are statics and never travel through either stack.
        #[cfg(not(feature = "browser"))]
        let (board, startup) = unsafe { DSP.boot() };
        // Radio calibration needs the board's 24 MHz clock while CPU1
        // is still held. Borrow it for the handshake before the panel
        // clock takes ownership of the timers.
        #[cfg(feature = "browser")]
        let board = fm1::Board::take().expect("board");
        #[cfg(feature = "browser")]
        let fft = crate::key_lock::fft::Fft::new(&board);
        #[cfg(all(feature = "bench", not(feature = "browser")))]
        let bench = crate::bench::Bench::new(&board);
        #[cfg(feature = "browser")]
        let stick = {
            let port = board.take_usb().expect("one USB0 owner");
            // Clear retained loader enables before RTICX installs IRQ 9.
            let port = port.probe().into_port();
            Some(port.into())
        };
        // Probe before the DAC starts, with CPU1 held. No store borrow
        // survives the probe or spans the DSP launch.
        #[cfg(feature = "browser")]
        let archive = Some(crate::hot_cues::Archive::load(&board));
        #[cfg(djfm_hub)]
        let installer = install::Installer::new(&board);
        #[cfg(feature = "browser")]
        let radio = crate::radio::Radio::new(board.radio.bluetooth());
        #[cfg(feature = "browser")]
        // SAFETY: The reset hook and stacks are the same as for DSP.boot().
        // RTICX still masks CPU0 interrupts. Radio setup has returned.
        // SOFT6, the debug registers, and the exception vector remain free.
        // Neither cache RAM nor flash storage is in use.
        let startup = unsafe { DSP.boot_with_timers(&board.timers) };
        let (wake, polls) = make_channel!(bool, 1);
        #[cfg(feature = "browser")]
        let controls = Controls::boot();
        #[cfg(not(feature = "browser"))]
        let controls = Controls::new();
        let (ready, updates) = make_channel!((), 1);
        let timers = Clock::start(board.timers.with_panel_scan_rate());
        let delay = timers.clock();
        let mut panel = board.panel.into_controls();
        panel.enable_battery();
        static SLOT: ConstStaticCell<Block> = ConstStaticCell::new(Block::new());
        static LINES: ConstStaticCell<Storage> = ConstStaticCell::new(Storage::new());
        let (driver, output) = startup
            .start_blocking(board.audio, SLOT.take(), || {
                Mixer::new(
                    LINES.take(),
                    #[cfg(feature = "browser")]
                    fft,
                )
            })
            .expect("audio worker");
        (
            Shared {
                input: (controls, MasterLevel::MIN),
                status: Status {
                    // Do not let a fast mount beat the first DAC report.
                    #[cfg(feature = "browser")]
                    splash: Some(0),
                    ..Status::default()
                },
            },
            TaskInits {
                panel: Panel {
                    wake,
                    timers,
                    panel: panel.into(),
                    leds: Leds::default(),
                    lights: PanelLights::default(),
                    router: PanelRouter::new(),
                    recovery: TapHold::new(2 * Timers::CRYSTAL_HZ),
                },
                service: Service {
                    polls,
                    #[cfg(feature = "browser")]
                    stick,
                    #[cfg(feature = "browser")]
                    archive,
                    #[cfg(djfm_hub)]
                    installer,
                    #[cfg(feature = "browser")]
                    radio,
                    #[cfg(all(feature = "bench", not(feature = "browser")))]
                    bench,
                },
                audio: Audio {
                    driver,
                    output: Some(output),
                    ready,
                    ticks: 0,
                    #[cfg(feature = "browser")]
                    paused: false,
                    #[cfg(feature = "browser")]
                    silence: crate::hot_cues::Silence::default(),
                },
                draw: Draw {
                    port: Some(board.display.into()),
                    updates,
                    delay,
                },
            },
        )
    }

    #[post_init]
    fn start() {
        Service::spawn(()).expect("one recovery task");
        Draw::spawn(()).expect("one LCD");
    }

    #[task(binds=TIMER5,priority=3,shared=[input,status])]
    struct Panel {
        wake: Sender<'static, bool, 1>,
        timers: Timer5,
        panel: Cpu0<panel::Controls>,
        leds: Leds,
        lights: PanelLights,
        router: PanelRouter,
        recovery: TapHold,
    }
    impl RticTask for Panel {
        fn exec(&mut self) {
            #[cfg(feature = "browser")]
            let tick = fm1::time::ticks();
            self.timers.on_interrupt();
            #[cfg(feature = "browser")]
            if tick != fm1::time::ticks() {
                fm1::usb_host::on_usb0_tick();
            }
            #[cfg(feature = "browser")]
            {
                crate::browser::clock::tick();
            }
            let Some(scan) = self.panel.scan(&self.leds) else {
                return;
            };
            let now = cycles();
            self.lights.steps = self.shared().status.lock(|s| s.fx_steps);
            let mut input = self.shared().input;
            let (leds, reset) = input.lock(|(controls, master)| {
                let reset = controls.scan_panel(&mut self.router, &scan, &mut self.recovery, now);
                if let Some(level) = scan.master() {
                    *master = level;
                }
                (controls.leds(&mut self.lights, fm1::time::ticks()), reset)
            });
            self.leds = leds;
            if reset || cfg!(any(feature = "bench", feature = "browser")) {
                let _ = self.wake.try_send(reset);
            }
        }
    }

    // Run recovery between USB polls. The OCT chord must never reset a
    // bench unit halfway through a DMA copy. A full queue coalesces polls
    // and a held chord retries on the next completed panel sweep.
    #[async_task(priority = 1, shared = [input, status])]
    struct Service {
        polls: Receiver<'static, bool, 1>,
        #[cfg(feature = "browser")]
        stick: Option<Cpu0<fm1::usb::UsbPort>>,
        #[cfg(feature = "browser")]
        archive: Option<crate::hot_cues::Archive>,
        #[cfg(djfm_hub)]
        installer: install::Installer,
        #[cfg(all(feature = "bench", not(feature = "browser")))]
        bench: crate::bench::Bench,
        #[cfg(feature = "browser")]
        radio: crate::radio::Radio,
    }
    impl RticAsyncTask for Service {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            #[cfg(feature = "browser")]
            {
                let port = self.stick.take().expect("one USB0 owner").into_inner();
                let archive = crate::hot_cues::Shared::new(self.archive.take().expect("cue book"));
                let mut input = self.shared().input;
                let usb = crate::browser::usb::run(port, &archive, |visit| {
                    input.lock(|(controls, _)| visit(controls));
                });
                // End both futures before shutting down the radio or entering
                // the synchronous installer. The recovery chord still wins ties.
                let result = embassy_futures::select::select(self.service(&archive), usb).await;
                #[cfg(djfm_hub)]
                if let embassy_futures::select::Either::Second((device, update)) = result {
                    self.radio.stop();
                    let flash = archive.into_inner().into_flash();
                    self.installer.run(device, update, flash);
                }
                #[cfg(not(djfm_hub))]
                drop(result);
            }
            #[cfg(not(feature = "browser"))]
            self.service().await;
            peer::download();
        }
    }

    impl Service {
        async fn service(&mut self, #[cfg(feature = "browser")] archive: &crate::hot_cues::Shared) {
            #[cfg(feature = "browser")]
            let mut started = 0;
            #[cfg(feature = "browser")]
            let mut session = crate::session::Session::default();
            #[cfg(feature = "browser")]
            let mut last_retry = 0;
            loop {
                if self.polls.recv().await.expect("panel owns wake sender") {
                    #[cfg(all(feature = "bench", not(feature = "browser")))]
                    {
                        self.bench.detach();
                    }
                    return;
                }
                #[cfg(feature = "browser")]
                {
                    use crate::hot_cues::Save;
                    let now = fm1::time::ticks();
                    // A PLAY can race the panel request. Recheck at the
                    // service boundary, then freeze gestures until resume.
                    let phase = self.shared().input.lock(|(c, _)| {
                        if c.cue_save.busy() {
                            c.cue_save = c.cue_save.poll(c.stopped(), now, &mut started);
                        }
                        c.cue_save
                    });
                    if phase == Save::Muted {
                        // Both DMA halves are silent. No shared lock is
                        // held while the BSP parks CPU1 and writes NOR.
                        let result = archive.borrow_mut().save();
                        self.shared().input.lock(|(c, _)| c.cue_save = result);
                    }
                    if phase.paused() {
                        continue;
                    }
                }
                #[cfg(all(feature = "bench", not(feature = "browser")))]
                if let Some(event) = self.bench.poll() {
                    self.shared()
                        .input
                        .lock(|(controls, _)| event.apply(controls));
                }
                #[cfg(feature = "browser")]
                {
                    // Never wait on the radio with a shared resource held.
                    // Take one short lock per gesture, so a panel sweep or
                    // DAC interrupt can run between adjacent MIDI packets.
                    let now = fm1::time::ticks();
                    let status = self.shared().status.lock(|s| *s);
                    let (retry, standalone) = self.shared().input.lock(|(c, _)| {
                        let standalone = c.startup == crate::startup::Startup::Standalone;
                        (c.retry, standalone)
                    });
                    if standalone {
                        self.radio.stop();
                    }
                    let link = self.radio.poll(now, retry != last_retry);
                    last_retry = retry;
                    self.shared().input.lock(|(c, _)| {
                        c.pairing_failed = matches!(link, crate::radio::LinkState::PairFailed(_));
                    });
                    if session.transition(link, self.radio.peer, now) {
                        self.shared().input.lock(|(c, _)| {
                            session.surface.release(c);
                            c.detach_fx();
                        });
                    }
                    // A hardware failure can drop the link before the next
                    // frame. Query the latched fault even while scanning.
                    let aes = if self.shared().input.lock(|(c, _)| c.diagnostics) {
                        self.radio.packet_aes()
                    } else {
                        crate::radio::PacketAes::Unknown
                    };
                    if matches!(link, crate::radio::LinkState::Ready(_)) {
                        for _ in 0..16 {
                            match self.radio.receive() {
                                Ok(Some(packet)) => {
                                    self.shared().input.lock(|(c, _)| {
                                        session.timed(c, status, packet, now);
                                    });
                                    if let Some((i, key, frame)) = session.surface.edited.take() {
                                        let staged = archive.borrow_mut().edit(i, key, frame);
                                        self.shared().input.lock(|(c, _)| {
                                            if staged {
                                                c.cue_save = c.cue_save.edited();
                                            } else {
                                                c.volatile_cues = true;
                                            }
                                        });
                                    }
                                }
                                Ok(None) => break,
                                Err(_) => {
                                    self.shared().input.lock(|(c, _)| session.gap(c));
                                    break;
                                }
                            }
                        }
                        let controls = self.shared().input.lock(|(c, _)| {
                            #[cfg(feature = "led-lab")]
                            {
                                session.tick(c, now);
                            }
                            #[cfg(not(feature = "led-lab"))]
                            {
                                session.surface.tick(c, now);
                            }
                            *c
                        });
                        session.feedback(&controls, status, now, |packet| {
                            self.radio.send(packet, now)
                        });
                    }
                    self.shared().status.lock(|s| {
                        session.publish(s);
                        s.packet_aes = aes;
                    });
                }
            }
        }
    }

    #[task(binds=ALNK0,priority=2,shared=[input,status])]
    struct Audio {
        driver: Driver<Block, ()>,
        output: Option<Output>,
        ready: Sender<'static, (), 1>,
        ticks: u32,
        #[cfg(feature = "browser")]
        paused: bool,
        #[cfg(feature = "browser")]
        silence: crate::hot_cues::Silence,
    }
    impl RticTask for Audio {
        fn exec(&mut self) {
            #[cfg(djfm_hub)]
            if install::stopping(&mut self.driver, &mut self.output) {
                return;
            }
            #[cfg(feature = "browser")]
            if self.shared().input.lock(|(c, _)| c.cue_save.paused()) {
                self.paused = true;
                let parked = self.driver.park();
                let mut gap = fm1_audio::RefillInterval::First;
                let Some(output) = self.output.as_mut() else {
                    return;
                };
                let result = output.render_with_interval(MasterLevel::MIN, |_, step| {
                    gap = step;
                });
                if self.silence.ready(parked, result, gap) {
                    self.shared().input.lock(|(c, _)| {
                        c.cue_save = crate::hot_cues::Save::Muted;
                    });
                }
                return;
            }
            #[cfg(feature = "browser")]
            let mut intro = crate::startup::Intro::Pending;
            #[cfg(feature = "browser")]
            let mut watch = false;
            let (settings, fx, drive_db, master) = self.shared().input.lock(|(c, m)| {
                #[cfg(feature = "browser")]
                {
                    intro = c.intro;
                    watch = c.watch_cues();
                }
                (c.decks, c.fx, c.master_drive(), *m)
            });
            // On a hop with cold flash, CPU1 can finish just after the
            // IRQ. The released DAC half is still writable. As in the
            // synth firmware, allow only a current job to catch up. Cap
            // this at 1/12 of a block (242 us) to leave USB time on CPU0.
            // A sustained overload still drops blocks and increments XR.
            #[cfg(feature = "browser")]
            let wait = if settings.iter().any(|d| d.playing && d.key_lock) {
                fm1_audio::BLOCK_TICKS / 12
            } else {
                0
            };
            #[cfg(not(feature = "browser"))]
            let wait = 0;
            let Some(output) = self.output.as_mut() else {
                return;
            };
            #[cfg(feature = "browser")]
            let mut quiet = false;
            let Some(half) = self
                .driver
                .refill_with_ready_wait(output, master, wait, |_, _pcm| {
                    #[cfg(feature = "browser")]
                    if watch {
                        quiet = crate::hot_cues::quiet(_pcm);
                    }
                })
                .expect("CPU1 healthy")
            else {
                return;
            };
            let accepted = half.current && half.result == Refill::Written;
            let dma_gap = half.dma_gap;
            let finished = half.completed.map(|job| job.slot.status);
            #[cfg(feature = "browser")]
            if watch {
                self.shared().input.lock(|(c, _)| {
                    c.cue_save = c.cue_save.observe(quiet && accepted && !dma_gap);
                });
            }
            #[cfg(feature = "browser")]
            if finished.is_some_and(|s| s.key_fault) {
                self.shared().input.lock(|(controls, _)| {
                    if !controls.key_fault {
                        controls.key_fault = true;
                        for deck in &mut controls.decks {
                            deck.key_lock = false;
                        }
                    }
                });
            }
            self.driver.request(|block, host| {
                block.settings = settings;
                block.fx = fx;
                block.drive_db = drive_db;
                #[cfg(feature = "browser")]
                {
                    block.intro = intro;
                    block.analysis.next();
                    for (i, window) in block.usb.iter_mut().enumerate() {
                        crate::stream::pull(i, settings[i], window, &mut block.analysis);
                    }
                }
                host.begin_block(|()| Ok(()))
            });
            #[cfg(feature = "browser")]
            if core::mem::take(&mut self.paused) {
                // The first request after parking primes the worker. Its
                // intentional silent half is not a playback underrun.
                self.silence = crate::hot_cues::Silence::default();
                return;
            }
            // Include late renders in the high-water mark. Only show the
            // position and peaks for a block that actually reached the DAC.
            self.shared().status.lock(|s| {
                if let Some(done) = &finished {
                    #[cfg(feature = "browser")]
                    if done.render_us >= s.render_us {
                        s.lock_us = done.lock_us;
                    }
                    s.render_us = s.render_us.max(done.render_us);
                    #[cfg(feature = "browser")]
                    {
                        s.key_fault = done.key_fault;
                    }
                }
                s.refill(
                    dma_gap,
                    finished.as_ref().filter(|_| accepted),
                    fm1::time::ticks(),
                );
            });

            // One 60 Hz display period spans 400,000 crystal ticks. Keep
            // the residual ticks so the 128-frame blocks introduce no drift.
            const PERIOD: u32 = Timers::CRYSTAL_HZ / 60;
            self.ticks = self.ticks.wrapping_add(fm1_audio::BLOCK_TICKS);
            if self.ticks >= PERIOD {
                self.ticks = self.ticks.wrapping_sub(PERIOD);
                let _ = self.ready.try_send(());
            }
        }
    }

    #[cfg(feature = "browser")]
    #[task(binds=USB0,priority=2,init=generated)]
    struct UsbIn;
    #[cfg(feature = "browser")]
    impl RticTask for UsbIn {
        fn exec(&mut self) {
            fm1::usb_host::on_usb0_interrupt();
        }
    }

    #[task(binds=SPI1,priority=1,init=generated)]
    struct SpiDone;
    impl RticTask for SpiDone {
        fn exec(&mut self) {
            on_spi1_interrupt();
        }
    }

    #[async_task(priority=1, shared=[input,status])]
    struct Draw {
        port: Option<Cpu0<DisplayPort>>,
        updates: Receiver<'static, (), 1>,
        delay: Clock,
    }
    impl RticAsyncTask for Draw {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            let mut lcd = self
                .port
                .take()
                .expect("one display")
                .into_inner()
                .init_with_clock(SpiClock::Div1)
                .expect("ST7789");
            // The first completed window turns the panel on. Clear the
            // entire LCD before sending the first frame.
            #[cfg(feature = "browser")]
            {
                lcd.as_async(&mut self.delay)
                    .expect("SPI1")
                    .fill_rect(0, 0, 240, 240, 0)
                    .await
                    .expect("ST7789 clear");
            }
            static SURFACE: ConstStaticCell<Pixels> = ConstStaticCell::new(blank());
            let pixels = SURFACE.take();
            let mut screen = Screen::new();
            #[cfg(feature = "browser")]
            let mut last_usb_fault = [0; 32];
            let mut mark = cycles();
            let mut count = 0_u16;
            let mut fps = 0;
            #[cfg(feature = "browser")]
            let mut last_paint = 0_u32;
            loop {
                self.updates
                    .recv()
                    .await
                    .expect("audio owns refresh sender");
                let mut status = self.shared().status.lock(|s| *s);
                status.fps = fps;
                status.ticks = fm1::time::ticks();
                // Resolve USB and MIDI together at the display boundary.
                // The checked drive, SEL binding and footer must belong
                // to one snapshot even if USB mounted between radio polls.
                let controls = self.shared().input.lock(|(controls, _)| {
                    #[cfg(feature = "browser")]
                    {
                        controls.check_startup(status.ticks, status.link, status.splash.is_some());
                    }
                    *controls
                });
                #[cfg(feature = "browser")]
                {
                    let delay = crate::stream::display_budget(&controls.decks, &mut status);
                    if status.ticks.wrapping_sub(last_paint) < delay {
                        continue;
                    }
                    last_paint = status.ticks;
                    if let Some(line) = crate::browser::usb::FAILURE.try_take() {
                        last_usb_fault = line;
                    }
                    status.usb_fault = last_usb_fault;
                    if last_usb_fault == [0; 32] {
                        use crate::hot_cues::Save;
                        let line: &[u8] = match controls.cue_save {
                            Save::Failed => b"CUE SAVE FAILED - RETRY",
                            _ if controls.volatile_cues => b"SOME CUES RAM ONLY",
                            Save::Dirty(_) => b"CUES UNSAVED",
                            _ => b"",
                        };
                        if !line.is_empty() {
                            status.usb_fault.fill(b' ');
                        }
                        if let Some(dst) = status.usb_fault.get_mut(..line.len()) {
                            dst.copy_from_slice(line);
                        }
                    }
                }
                #[cfg(feature = "browser")]
                if let Some(page) = crate::browser::usb::PAGE.try_take() {
                    screen.set_page(page);
                }
                let dirty = screen.draw(pixels, &controls, status);
                #[cfg(feature = "browser")]
                if controls.browser.open {
                    let pages = screen.pages();
                    if pages != controls.browser.pages() {
                        self.shared().input.lock(|(c, _)| {
                            c.browser.show_pages(&controls.browser, pages);
                        });
                    }
                }
                if dirty.iter().any(Option::is_some) {
                    let mut bus = lcd.as_async(&mut self.delay).expect("SPI1");
                    for area in dirty.into_iter().flatten() {
                        // One window per rectangle. On large transfers the
                        // BSP sends one half while we fill the other.
                        bus.write_rect_rows(area.x, area.y, area.w, area.h, |y, row| {
                            area.pack_row(pixels, y, row);
                        })
                        .await
                        .expect("SPI1 rectangle");
                    }
                    drop(bus);
                    #[cfg(feature = "browser")]
                    if controls.intro == crate::startup::Intro::Pending {
                        self.shared().input.lock(|(c, _)| c.intro.presented());
                    }
                    count = count.saturating_add(1);
                }
                let now = cycles();
                if now.wrapping_sub(mark) >= Timers::CRYSTAL_HZ {
                    fps = count;
                    count = 0;
                    mark = now;
                }
            }
        }
    }
}
