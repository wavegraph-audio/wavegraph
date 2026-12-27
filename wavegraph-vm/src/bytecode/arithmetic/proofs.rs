//! Check the transitions that can turn a cached count into a stale read.
//! The evaluator itself is compared with eager arithmetic in the DSP tests.

use super::{Cache, PLANES, Vec, WORDS, gain, plane_count};

/// The host can request any block length. Check the exact breakpoints
/// independently of the division in the constructor, including zero.
#[kani::proof]
fn complete_planes_fit_the_store() {
    let frames: usize = kani::any();
    let planes = plane_count(frames);
    let expected = match frames {
        1..=128 => 4,
        129..=170 => 3,
        171..=256 => 2,
        257..=512 => 1,
        _ => 0,
    };
    assert_eq!(planes, expected);
    assert!(planes <= PLANES);
    assert!(planes * frames <= WORDS);
}

/// The denominator is positive, so Euclidean division rounds toward
/// negative infinity. Compare the shifted implementation to that quotient
/// on all signed counts and all Q7 gain codes, including both guard rails.
#[kani::proof]
fn gain_floors_then_saturates() {
    let count: i32 = kani::any();
    let level: u8 = kani::any();
    let product = i64::from(count) * i64::from(level);
    let expected = product
        .div_euclid(128)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    assert_eq!(i64::from(gain(count, level)), expected);
}

/// Two operands and an unrelated bus cover every aliasing pattern.
/// A pending instruction contributes one reader per distinct input.
#[kani::proof]
#[kani::unwind(4)]
fn release_counts_each_source_once() {
    let before: [u8; 3] = kani::any();
    let mut readers = before;
    let inputs: [u8; 2] = kani::any();
    for id in inputs {
        kani::assume(id < 3);
        kani::assume(before[usize::from(id)] > 0);
    }
    let mut cache = Cache {
        words: &mut [],
        readers: &mut readers,
        held: [None; PLANES],
        planes: 1,
    };
    cache.release(inputs);
    for id in 0..3_u8 {
        let i = usize::from(id);
        assert_eq!(readers[i], before[i] - u8::from(inputs.contains(&id)));
    }
}

/// A reverse walk selects each producer at most once. The first live
/// producers in this order must fill the available slots, even if the
/// fifth producer also has a reader. Test all subsets and capacities.
#[kani::proof]
#[kani::unwind(6)]
fn consider_selects_the_newest_live_results() {
    let planes: usize = kani::any();
    kani::assume(planes <= PLANES);
    let mut readers: [u8; 5] = kani::any();
    let selected: [bool; 5] = kani::any();
    let cache = Cache {
        words: &mut [],
        readers: &mut readers,
        held: [None; PLANES],
        planes,
    };
    let mut candidates = Vec::new();
    let mut expected = 0;
    for bus in (0..5_u8).rev() {
        let id = usize::from(bus);
        if selected[id] {
            cache.consider(bus, &mut candidates);
            if cache.readers[id] > 0 && expected < planes {
                assert_eq!(candidates[expected], bus);
                expected += 1;
            }
        }
        assert_eq!(candidates.len(), expected);
    }
}

/// The allocator only indexes reader counts for old buses. Allow eight
/// old labels, arbitrary incoming IDs, gaps, and expired values. In the
/// evaluator the two lists are disjoint and each contains no duplicates.
#[kani::proof]
#[kani::unwind(5)]
fn retain_preserves_live_planes_and_reports_each_write() {
    let planes: usize = kani::any();
    let offered: usize = kani::any();
    kani::assume(offered <= planes && planes <= PLANES);
    let mut readers: [u8; 8] = kani::any();
    let held: [Option<u8>; PLANES] = kani::any();
    for (i, &slot) in held.iter().enumerate() {
        if let Some(bus) = slot {
            kani::assume(i < planes && bus < 8);
        }
    }
    let mut cache = Cache {
        words: &mut [],
        readers: &mut readers,
        held,
        planes,
    };
    let new: [u8; PLANES] = kani::any();
    let writes = cache.retain(&new[..offered]);

    // Surviving counts keep their slots. Each vacant slot takes at most
    // one new bus and reports exactly that write in slot order. Thus
    // no plane can have two owners and no load can see an unwritten bus.
    let mut used = 0;
    for i in 0..PLANES {
        let plane = u8::try_from(i).expect("four planes");
        if held[i].is_some_and(|bus| cache.readers[usize::from(bus)] != 0) {
            assert_eq!(cache.held[i], held[i]);
        } else if i < planes && used < offered {
            assert_eq!(cache.held[i], Some(new[used]));
            assert_eq!(writes[used], (plane, new[used]));
            used += 1;
        } else {
            assert!(cache.held[i].is_none());
        }
    }
    assert_eq!(writes.len(), used);
}

/// Model a meter reading a sum when one source plane must immediately
/// become the result plane. The other source remains live. The meter
/// gets PCM, while the next arithmetic operation needs the i32 count.
#[kani::proof]
#[kani::unwind(5)]
fn wide_mix_reads_before_reusing_a_plane() {
    use super::{BusFormat, Deferred, Op, Plan, Store};
    use wavegraph_core::sample::I24;

    let [x, y]: [i32; 2] = kani::any();
    let dst = u8::from(kani::any::<bool>());
    let mut store = Store::new();
    store.words[0] = x;
    store.words[1] = y;
    let ops = [Op::Mix { left: 0, right: 1 }];
    let mut vm = Deferred::new(&ops, &mut store, 1, BusFormat::I24);
    vm.arithmetic.insert(0);
    vm.arithmetic.insert(1);
    let mut plan = Plan {
        first: 2,
        ops: &ops,
        load: [Some(0), Some(1), None, None],
        ..Plan::default()
    };
    plan.selected.insert(2);
    plan.publish.insert(2);
    plan.store.push((dst, 2)).expect("one write");

    let mut buses = [
        [I24::from_pcm_i32(x)],
        [I24::from_pcm_i32(y)],
        [I24::SILENCE],
    ];
    vm.wide(&plan, &mut buses, |s| s.inner(), I24::from_pcm_i32);
    let sum = (i64::from(x) + i64::from(y)).clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    assert_eq!(i64::from(vm.cache.words[usize::from(dst)]), sum);
    assert_eq!(
        vm.cache.words[usize::from(dst ^ 1)],
        if dst == 0 { y } else { x }
    );
    assert_eq!(
        i64::from(buses[2][0].inner()),
        sum.clamp(-8_388_608, 8_388_607)
    );
}
