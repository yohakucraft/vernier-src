//! The clock checked against time counted in integer ticks that every rate divides.
#[path = "../examples/support/mod.rs"]
mod support;

use std::sync::Arc;
use vernier_src::{
    ClockError, Kernel, PhaseBank, Prototype, Ratio, SegmentPlan, SnapClock, Stream,
};

const RATES: [u32; 18] = [
    8_000, 11_025, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800,
    384_000, 705_600, 768_000, 44_099, 48_001, 12_345, 96_001,
];

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

fn ratio(n: i128, d: i128) -> Ratio {
    Ratio::new(n, d).unwrap()
}

/// Joins neighbouring tracks of equal rate.
fn segments(tracks: &[(u32, u64)]) -> Vec<(u32, Vec<u64>)> {
    let mut out: Vec<(u32, Vec<u64>)> = Vec::new();
    for &(rate, n) in tracks {
        match out.last_mut() {
            Some((last, lengths)) if *last == rate => lengths.push(n),
            _ => out.push((rate, vec![n])),
        }
    }
    out
}

/// Plans a sequence the way a player would: length and next rate only at the end.
fn plan(output_rate: u32, segments: &[(u32, Vec<u64>)]) -> Vec<SegmentPlan> {
    let mut clock = SnapClock::new(output_rate).unwrap();
    let mut at_once = clock.clone();
    let mut plans = Vec::new();
    for (i, (rate, lengths)) in segments.iter().enumerate() {
        let n = lengths.iter().sum();
        let next = segments.get(i + 1).map(|s| s.0);
        let plan = if *rate == output_rate {
            clock.append_native(n).unwrap()
        } else {
            let start = clock.begin_conversion(*rate).unwrap();
            let plan = clock.finish_conversion(n, next).unwrap();
            assert_eq!(plan.start(), start);
            plan
        };
        assert_eq!(at_once.advance(*rate, n, next), Ok(plan));
        assert_eq!(at_once, clock);
        plans.push(plan);
    }
    plans
}

fn gcd(a: i128, b: i128) -> i128 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[test]
fn no_frame_is_lost_shared_or_late() {
    let ticks = RATES
        .iter()
        .fold(1, |a, &r| a / gcd(a, i128::from(r)) * i128::from(r));
    let mut rng = Rng(20_261_224);
    let (mut native, mut converted, mut empty) = (0, 0, 0);
    for case in 0..3000 {
        let fo = RATES[rng.below(18) as usize];
        let tracks: Vec<_> = (0..2 + rng.below(13))
            .map(|_| {
                let rate = RATES.get(rng.below(22) as usize).copied().unwrap_or(fo);
                let n = match rng.below(100) {
                    0..15 => rng.below(4),
                    15..40 => rng.below(400),
                    _ => rng.below(3_000_000),
                };
                (rate, n)
            })
            .collect();
        let segments = segments(&tracks);
        // Exact time in output frames, times `ticks`.
        let (mut now, mut owned) = (0_i128, 0_u64);
        for (i, ((rate, lengths), plan)) in segments.iter().zip(plan(fo, &segments)).enumerate() {
            let step = ticks / i128::from(*rate) * i128::from(fo);
            let n: u64 = lengths.iter().sum();
            let then = now + i128::from(n) * step;
            let start = plan.start();
            assert_eq!(start.first(), owned, "case {case}, segment {i}");
            let early = i128::from(start.first()) * ticks - now;
            if *rate == fo {
                native += 1;
                assert_eq!(
                    i128::from(start.first()),
                    (now + ticks / 2).div_euclid(ticks)
                );
                assert_eq!(plan.output_frames(), n);
                assert_eq!(start.snap_offset(), ratio(early, ticks));
                assert_eq!(start.phase(), Ratio::ZERO);
            } else {
                converted += 1;
                assert!(early.abs() < ticks);
                assert!((i128::from(plan.end()) * ticks - then).abs() < ticks);
                let phase = ratio(early * i128::from(*rate), ticks * i128::from(fo));
                assert_eq!((start.phase(), start.snap_offset()), (phase, Ratio::ZERO));
                if i + 1 == segments.len() {
                    assert_eq!(i128::from(plan.end()), (then + ticks - 1) / ticks);
                }
            }
            let (mut inputs, mut from) = (0, start.first());
            let spans = plan.track_spans(lengths).unwrap();
            for (j, (n, span)) in lengths.iter().zip(&spans).enumerate() {
                inputs += n;
                let to = if j + 1 == lengths.len() {
                    plan.end()
                } else if *rate == fo {
                    from + n
                } else if inputs == 0 {
                    from
                } else {
                    let cut = now + i128::from(inputs) * step;
                    (((cut + ticks - 1) / ticks) as u64).clamp(start.first(), plan.end())
                };
                assert_eq!(*span, from..to, "case {case}, segment {i}, track {j}");
                empty += usize::from(span.is_empty());
                from = to;
            }
            (now, owned) = (then, plan.end());
        }
    }
    assert!(native > 1000 && converted > 1000 && empty > 100);
}

#[test]
fn worked_example() {
    let tracks = [
        (44_100, 1000),
        (48_000, 1000),
        (48_000, 500),
        (96_000, 999),
        (44_100, 1001),
    ];
    let plans = plan(48_000, &segments(&tracks));
    let summary: Vec<_> = plans
        .iter()
        .map(|p| {
            (
                p.start().first(),
                p.end(),
                p.start().snap_offset(),
                p.start().phase(),
            )
        })
        .collect();
    let expected = [
        (0, 1088, Ratio::ZERO, Ratio::ZERO),
        (1088, 2588, ratio(-64, 147), Ratio::ZERO),
        (2588, 3087, Ratio::ZERO, ratio(-128, 147)),
        (3087, 4178, Ratio::ZERO, ratio(-55, 64)),
    ];
    assert_eq!(summary, expected);
}

#[test]
fn refused_operations_leave_the_clock_unchanged() {
    assert_eq!(SnapClock::new(0), Err(ClockError::Rate));
    assert_eq!(SnapClock::new(768_001), Err(ClockError::Rate));
    let mut clock = SnapClock::new(48_000).unwrap();
    assert_eq!(clock.begin_conversion(48_000), Err(ClockError::Rate));
    assert_eq!(
        clock.finish_conversion(1, None),
        Err(ClockError::NoConversion)
    );
    clock.begin_conversion(96_000).unwrap();
    let open = clock.clone();
    assert_eq!(
        clock.begin_conversion(44_100),
        Err(ClockError::ConversionPending)
    );
    assert_eq!(clock.append_native(1), Err(ClockError::ConversionPending));
    assert_eq!(clock.finish_conversion(1, Some(0)), Err(ClockError::Rate));
    assert_eq!(clock.finish_conversion(u64::MAX, None).map(|_| ()), Ok(()));
    clock = open;
    // Half a frame, announced as followed by another conversion: owned by the next one.
    assert_eq!(clock.finish_conversion(1, Some(44_100)).unwrap().end(), 0);
    let closed = clock.clone();
    assert_eq!(clock.append_native(5), Err(ClockError::BoundaryMismatch));
    assert_eq!(
        clock.begin_conversion(88_200),
        Err(ClockError::UnexpectedRate)
    );
    assert_eq!(clock, closed);
    // Announced as followed by a native segment, the tie goes to the later frame.
    clock.reset();
    assert_eq!(clock.advance(96_000, 1, Some(48_000)).unwrap().end(), 1);
    let native = clock.append_native(3).unwrap();
    assert_eq!(
        (native.start().snap_offset(), native.end()),
        (ratio(1, 2), 4)
    );
    clock.reset();
    let last = clock.advance(96_000, 3, None).unwrap();
    assert_eq!(last.track_spans(&[1, 1, 1]).unwrap(), [0..1, 1..1, 1..2]);
    for lengths in [&[1, 1][..], &[4], &[]] {
        assert_eq!(
            last.track_spans(lengths),
            Err(ClockError::InvalidTrackLengths)
        );
    }
    assert_eq!(clock.begin_conversion(44_100), Err(ClockError::Finished));
    clock.reset();
    clock.append_native(u64::MAX).unwrap();
    let full = clock.clone();
    assert_eq!(clock.append_native(1), Err(ClockError::Overflow));
    assert_eq!(clock.advance(44_100, 1, None), Err(ClockError::Overflow));
    assert_eq!(clock, full);
}

/// Many coprime rates in a row exhaust the exact fraction. That is reported, not rounded.
#[test]
fn unrepresentable_time_is_refused() {
    let primes = (2_u32..).filter(|&p| (2..).take_while(|d| d * d <= p).all(|d| p % d != 0));
    let mut clock = SnapClock::new(48_000).unwrap();
    let mut refused = false;
    for pair in primes.take(400).collect::<Vec<_>>().windows(2) {
        let before = clock.clone();
        if let Err(e) = clock.advance(pair[0], 1, Some(pair[1])) {
            assert_eq!((e, &clock), (ClockError::Overflow, &before));
            refused = true;
            break;
        }
    }
    assert!(refused);
    // Common rates never get there.
    clock.reset();
    for i in 0..10_000 {
        let (rate, next) = if i % 2 == 0 {
            (44_100, 96_000)
        } else {
            (96_000, 44_100)
        };
        clock.advance(rate, 3_000_001, Some(next)).unwrap();
    }
}

/// Tracks of equal rate converted as one segment equal their concatenation, and each
/// converted segment continues at its exact time.
#[test]
fn planned_segments_keep_their_exact_time() {
    let taps = support::lowpass(0.9, 1.0, 180.0);
    let kernel = Kernel::new(&Prototype::new(&taps, None).unwrap()).unwrap();
    let list = [
        (44_100, 3000),
        (48_000, 700),
        (96_000, 5001),
        (44_100, 2000),
        (44_100, 1500),
    ];
    let segments = segments(&list);
    let mut seconds = 0.0;
    for ((rate, lengths), plan) in segments.iter().zip(plan(48_000, &segments)) {
        let n: u64 = lengths.iter().sum();
        if *rate != 48_000 {
            let bank = PhaseBank::new(&kernel, *rate, 48_000, plan.start().phase()).unwrap();
            let bank = Arc::new(bank);
            let tone = |t: f64| (std::f64::consts::TAU * 997.0 * t).sin();
            let at = |i: i64| tone(seconds + i as f64 / f64::from(*rate));
            // Real audio on both sides, so that only the timing is tested.
            let margin = bank.row_len() as i64;
            let before: Vec<_> = (-margin..0).map(at).collect();
            let input: Vec<_> = (0..n as i64 + margin + 8).map(at).collect();
            let mut stream = Stream::new(Arc::clone(&bank), 1, &before).unwrap();
            let out = stream.push(&input).unwrap();
            assert!(out.len() as u64 >= plan.output_frames());
            for (m, y) in (plan.start().first()..plan.end()).zip(out) {
                assert!((y - tone(m as f64 / 48_000.0)).abs() < 3e-9, "frame {m}");
            }
        }
        seconds += n as f64 / f64::from(*rate);
    }
}
