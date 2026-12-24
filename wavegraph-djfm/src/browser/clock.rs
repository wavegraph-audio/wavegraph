//! Drive Embassy's USB deadlines from the existing panel interrupt. Both
//! clocks share the 24 MHz crystal, so a two millisecond enumeration delay
//! does not have to round to a 10 ms transport tick.
use core::{cell::RefCell, task::Waker};
use critical_section::Mutex;
use embassy_time_driver::Driver;
use embassy_time_queue_utils::queue_generic::ConstGenericQueue;
use fm1::time::{Timers, cycles};

const _: () = assert!(embassy_time_driver::TICK_HZ == Timers::CRYSTAL_HZ as u64);

struct Time {
    previous: u32,
    elapsed: u64,
    // Every Embassy timeout belongs to the same RTICX Service task.
    queue: ConstGenericQueue<1>,
}

impl Time {
    fn sample(&mut self) -> u64 {
        // TIMER4 wraps after 2^32 / 24 MHz, about 179 seconds. Sampling
        // on each panel tick gives the true interval even across wrap.
        let now = cycles();
        self.elapsed = self
            .elapsed
            .wrapping_add(u64::from(now.wrapping_sub(self.previous)));
        self.previous = now;
        self.elapsed
    }
}

struct UsbClock(Mutex<RefCell<Time>>);
embassy_time_driver::time_driver_impl!(static CLOCK: UsbClock = UsbClock(Mutex::new(RefCell::new(
    Time { previous: 0, elapsed: 0, queue: ConstGenericQueue::new() }
))));

impl Driver for UsbClock {
    fn now(&self) -> u64 {
        critical_section::with(|cs| self.0.borrow_ref_mut(cs).sample())
    }

    fn schedule_wake(&self, at: u64, waker: &Waker) {
        critical_section::with(|cs| {
            self.0.borrow_ref_mut(cs).queue.schedule_wake(at, waker);
        });
    }
}

/// Acknowledge TIMER5 in RTICX first. Expiry only pends the dispatcher.
pub(crate) fn tick() {
    critical_section::with(|cs| {
        let mut time = CLOCK.0.borrow_ref_mut(cs);
        let now = time.sample();
        time.queue.next_expiration(now);
    });
}
