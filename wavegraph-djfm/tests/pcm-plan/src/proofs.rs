//! Kani checks on the decision to issue a second eight-sector USB read.
use super::*;
use stream::PcmDemand;

fn exchange(audio: bool) -> Exchange {
    // Missing hints include compressed audio and header reads. Exercise
    // those directly, independently of the range checks in PcmDemand.
    let pcm = if kani::any() {
        PcmDemand::new(kani::any(), kani::any(), kani::any())
    } else {
        None
    };
    Exchange {
        pcm: Cell::new(pcm),
        action: Cell::new(if audio { "AUDIO" } else { "OTHER" }),
    }
}

fn server() -> Server {
    let cluster: u8 = kani::any();
    kani::assume(cluster == 0 || cluster.is_power_of_two());
    Server {
        pending: kani::any(),
        blocks: kani::any(),
        in_flight: kani::any(),
        failed_bursts: kani::any(),
        medium: Medium {
            cluster,
            data_start: kani::any(),
            volume_end: kani::any(),
            confirmed: kani::any(),
            changed: kani::any(),
            sectors: [Sector { block: kani::any() }],
        },
    }
}

fn buffer() -> ReadBuffer {
    ReadBuffer {
        victim: usize::from(kani::any::<bool>()),
        promote: kani::any(),
        singles: kani::any(),
        runs: [kani::any()..kani::any(), kani::any()..kani::any()],
    }
}

#[kani::proof]
#[kani::unwind(6)]
fn queue_planner_bounds() {
    let audio = kani::any();
    let x = exchange(audio);
    let s = server();
    let b = buffer();
    let Some(p) = s.ahead(&x, &b) else {
        kani::cover!(s.pending == Some(0xffff_fff8) && audio && s.blocks == Some(u32::MAX));
        return;
    };
    assert!(audio && s.failed_bursts < 3 && s.in_flight.is_none());
    assert!(p.block & 7 == 0 && s.pending == Some(p.block) && p.victim < 2);
    let v = &b.runs[p.victim];
    assert!(v.start < p.block && v.end == p.block);
    let a = u64::from(p.block);
    let capacity = u64::from(s.blocks.expect("attached drive"));
    assert!(a + 8 <= capacity);
    for i in 0..2 {
        let range = &b.runs[i];
        assert!(b.singles[i] != Some(p.block));
        assert!(p.block < range.start || p.block >= range.end);
    }

    // Sequential access alone cannot justify a pair. Even a confirmed
    // cluster with room for both runs must serve unhinted audio singly.
    let m = &s.medium;
    let n = m.cluster;
    if x.pcm.get().is_none() {
        assert!(p.next.is_none());
        kani::cover!(m.same_cluster(p.block, 16) && a + 16 <= capacity);
    }
    let Some(next) = p.next else {
        kani::cover!(n == 8 && m.confirmed);
        return;
    };
    assert!(m.confirmed && !m.changed && m.sectors[0].block == 0);
    let start = u64::from(m.data_start);
    assert!(start > 0 && start <= a && n >= 16);
    assert_eq!(u64::from(next), a + 8);
    assert!(a + 16 <= capacity && a + 16 <= u64::from(m.volume_end));
    let pcm = x.pcm.get().expect("successor requires PCM demand");
    assert!(pcm.needs_next(p.block, m.data_start));

    // Mask off the sector offset to compare cluster bases independently.
    let mask = !(u64::from(n) - 1);
    assert_eq!((a - start) & mask, (a + 15 - start) & mask);
    for range in &b.runs {
        assert!(next < range.start || next >= range.end);
    }
    kani::cover!(n == 16 && p.victim == 0);
    kani::cover!(n == 128 && p.victim == 1);
    kani::cover!(a + 16 == capacity && capacity == u64::from(m.volume_end));
}

#[kani::proof]
fn pcm_byte_range() {
    // A non-empty packet fits when its last byte is representable and
    // its first and last sectors differ by at most 15. Widen the end
    // position to let the exclusive bound reach 2^64.
    let (pos, len, deck): (u64, u64, bool) = kani::any();
    let demand = PcmDemand::new(pos, len, deck);
    let end = u128::from(pos) + u128::from(len);
    let fits = len > 0 && end <= 1u128 << 64 && (end - 1) / 512 < u128::from(pos / 512) + 16;
    assert_eq!(demand.is_some(), fits);
    if let Some(demand) = demand {
        assert_eq!(demand.second, deck);
    }
    kani::cover!(len == 1 && pos == u64::MAX && fits);
    kani::cover!(len == 8192 && pos & 511 != 0 && !fits);
    kani::cover!(len == 0 && !fits);
}

#[kani::proof]
fn pcm_prediction_matches_full_position() {
    // At most 1152 stereo frames of either 16-bit or 24-bit samples.
    let pos = u64::from(kani::any::<u32>());
    let count = kani::any::<u16>();
    kani::assume((1..=1152).contains(&count));
    let wide = kani::any::<bool>();
    let bytes = u64::from(count) * if wide { 6 } else { 4 };
    let demand = PcmDemand::new(pos, bytes, kani::any()).expect("bounded PCM packet");

    // FAT can map a file cluster to any physical cluster. It preserves
    // the sector offset within it. Keep both runs in the same cluster.
    let n = match kani::any::<u8>() & 3 {
        0 => 16,
        1 => 32,
        2 => 64,
        _ => 128,
    };
    let lba: u32 = kani::any();
    let start: u32 = kani::any();
    let logical = u64::from(kani::any::<u32>());
    kani::assume((pos / 512..=(pos + bytes - 1) / 512).contains(&logical));
    kani::assume(start != 0 && start <= lba && lba <= u32::MAX - 16 && lba & 7 == 0);
    let off = (lba - start) & (n - 1);
    kani::assume(u64::from(off) == (logical & u64::from(n - 1)) && off + 16 <= n);

    // The second run begins eight sectors into this aligned request.
    // A packet ending at that byte exclusively needs just the first run.
    let need = demand.needs_next(lba, start);
    assert_eq!(need, (logical + 8) * 512 < pos + bytes);
    kani::cover!(!wide && count == 1152 && need && start & 15 != 0);
    kani::cover!(wide && count == 1152 && !need);
    kani::cover!(wide && need && logical < (pos + bytes - 1) / 512);
    kani::cover!(!need && (logical + 8) * 512 == pos + bytes);
    kani::cover!(need && (logical + 8) * 512 + 1 == pos + bytes);
}

#[kani::proof]
#[kani::unwind(6)]
fn new_page_only_on_confirmed_miss() {
    let x = exchange(true);
    let s = server();
    let block = kani::any::<u32>();
    let mut b = buffer();
    let old = b.clone().continuation(block);
    let page = s.burst_page(&mut b, block, &x);
    if let Some(p) = page {
        assert!(p < 2);
    }
    if old.is_some() {
        assert_eq!(old, page);
        return;
    }
    let Some(p) = page else { return };
    let m = &s.medium;
    let n = m.cluster;
    assert!(s.in_flight.is_none() && m.confirmed && !m.changed && m.sectors[0].block == 0);
    assert!(m.data_start > 0 && block >= m.data_start && n >= 8);
    assert_eq!(p, usize::from(x.pcm.get().expect("PCM page").second));
    assert!(u64::from(block) + 8 <= u64::from(m.volume_end));
    let mask = !(u32::from(n) - 1);
    assert_eq!(
        (block - m.data_start) & mask,
        (block + 7 - m.data_start) & mask
    );
    kani::cover!(p == 0 && n == 8);
    kani::cover!(p == 1 && n == 128 && block & 7 != 0);
}
