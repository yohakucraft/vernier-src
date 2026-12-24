//! Conversion checked against tones computed directly at the output times, and
//! against itself under every way of feeding it.
#[path = "../examples/support/mod.rs"]
mod support;

use std::{
    f64::consts::TAU,
    sync::{Arc, OnceLock, atomic::AtomicBool},
};
use vernier_src::{Error, Kernel, PhaseBank, Prototype, Ratio, Stream, TableKind, quantize};

fn kernel() -> &'static Kernel {
    static KERNEL: OnceLock<Kernel> = OnceLock::new();
    KERNEL.get_or_init(|| {
        let taps = support::lowpass(0.9, 1.0, 180.0);
        Kernel::new(&Prototype::new(&taps, None).unwrap()).unwrap()
    })
}

fn bank(fi: u32, fo: u32, start: (i128, i128)) -> Arc<PhaseBank> {
    let start = Ratio::new(start.0, start.1).unwrap();
    Arc::new(PhaseBank::new(kernel(), fi, fo, start).unwrap())
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn noise(&mut self, n: usize) -> Vec<f64> {
        (0..n)
            .map(|_| self.below(1 << 53) as f64 / (1_u64 << 53) as f64 - 0.5)
            .collect()
    }
}

fn bits(x: &[f64]) -> Vec<u64> {
    x.iter().map(|v| v.to_bits()).collect()
}

fn whole(bank: &Arc<PhaseBank>, channels: usize, input: &[f64], before: &[f64]) -> Vec<f64> {
    let mut stream = Stream::new(Arc::clone(bank), channels, before).unwrap();
    let mut out = stream.push(input).unwrap();
    out.extend(stream.finish(None).unwrap());
    out
}

const PAIRS: [(u32, u32); 12] = [
    (44_100, 48_000),
    (48_000, 44_100),
    (44_100, 88_200),
    (96_000, 48_000),
    (192_000, 44_100),
    (44_100, 192_000),
    (8_000, 48_000),
    (12_345, 96_001),
    (44_099, 48_001),
    (48_001, 44_099),
    (1, 3),
    (48_000, 48_000),
];
const STARTS: [(i128, i128); 4] = [(0, 1), (-147, 320), (1, 3), (-7, 2)];

/// The output must be the input signal evaluated at `start + m * fi / fo`.
#[test]
fn tones_land_on_the_exact_output_times() {
    for (fi, fo) in PAIRS {
        for start in STARTS {
            let b = bank(fi, fo, start);
            if b.kind() == TableKind::Identity {
                continue;
            }
            // Cycles per input sample, up to 0.9 of the lower Nyquist frequency.
            let edge = 0.45 * (f64::from(fo) / f64::from(fi)).min(1.0);
            let value = |t: f64| -> f64 {
                (1..=7)
                    .map(|i| (TAU * edge * f64::from(i) / 7.0 * t + f64::from(i)).sin() / 7.0)
                    .sum()
            };
            let frames = 3 * b.row_len();
            let input: Vec<f64> = (0..frames).map(|n| value(n as f64)).collect();
            let before: Vec<f64> = (-(b.row_len() as i32)..0)
                .map(|n| value(f64::from(n)))
                .collect();
            let mut stream = Stream::new(Arc::clone(&b), 1, &before).unwrap();
            let out = stream.push(&input).unwrap();
            assert!(out.len() > 10, "{fi} -> {fo}");
            let offset = start.0 as f64 / start.1 as f64;
            for (m, y) in out.iter().enumerate() {
                let t = offset + m as f64 * f64::from(fi) / f64::from(fo);
                let error = (y - value(t)).abs();
                assert!(
                    error < 3e-9,
                    "{fi} -> {fo} from {start:?}: frame {m} is off by {error:e}"
                );
            }
        }
    }
}

#[test]
fn tones_above_the_output_nyquist_are_rejected() {
    for (fi, fo) in [
        (48_000, 44_100),
        (96_000, 44_100),
        (192_000, 48_000),
        (48_001, 44_099),
    ] {
        let b = bank(fi, fo, (0, 1));
        let low = 0.5 * f64::from(fo) / f64::from(fi);
        for f in [low, (low + 0.5) / 2.0, 0.499] {
            let input: Vec<f64> = (0..4 * b.row_len())
                .map(|n| (TAU * f * n as f64 + 0.3).sin())
                .collect();
            let mut stream = Stream::new(Arc::clone(&b), 1, &[]).unwrap();
            let out = stream.push(&input).unwrap();
            let settled = b.row_len() * fo as usize / fi as usize + 1;
            let peak = out[settled..].iter().fold(0.0_f64, |a, x| a.max(x.abs()));
            assert!(peak < 3e-9, "{fi} -> {fo}: {f} leaks {peak:e}");
        }
    }
}

/// Blocks of any size, resuming anywhere, and any channel count: same bits.
#[test]
fn feeding_does_not_change_the_output() {
    let mut rng = Rng(20_261_224);
    for (fi, fo) in PAIRS {
        for start in STARTS {
            let b = bank(fi, fo, start);
            let frames = (2 * b.row_len()).max(400);
            for channels in [1, 2, 3, 6] {
                let input = rng.noise(frames * channels);
                let known = rng.below(2 * b.row_len() as u64) as usize;
                let before = rng.noise(known * channels);
                let expected = whole(&b, channels, &input, &before);
                let total = (expected.len() / channels) as u64;

                let mut stream = Stream::new(Arc::clone(&b), channels, &before).unwrap();
                let (mut out, mut at) = (Vec::new(), 0);
                while at < input.len() {
                    let n = (rng.below(90) as usize * channels).min(input.len() - at);
                    let frames = stream
                        .push_into(&input[at..at + n], &mut out, None)
                        .unwrap();
                    assert_eq!(
                        out.len() as u64,
                        stream.stats().output_end * channels as u64
                    );
                    assert!(frames <= stream.stats().output_end);
                    at += n;
                }
                stream.finish_into(Some(total), &mut out, None).unwrap();
                assert_eq!(
                    bits(&out),
                    bits(&expected),
                    "{fi} -> {fo}, {channels} channels"
                );
                assert_eq!(stream.stats().returned_frames, total);

                for c in 0..channels {
                    let one = |x: &[f64]| -> Vec<f64> {
                        x.iter().skip(c).step_by(channels).copied().collect()
                    };
                    let mono = whole(&b, 1, &one(&input), &one(&before));
                    assert_eq!(bits(&mono), bits(&one(&expected)));
                }

                for m in [0, 1, total / 2, total - 1] {
                    let from = b.required_input(m).start.max(0) as usize;
                    if from > frames {
                        continue;
                    }
                    let cut = (from + rng.below(50) as usize).min(frames);
                    let (context, rest) =
                        input[from * channels..].split_at((cut - from) * channels);
                    let bank = Arc::clone(&b);
                    let mut stream =
                        Stream::resume(bank, channels, m, from as u64, context, &before).unwrap();
                    let mut out = stream.push(rest).unwrap();
                    out.extend(stream.finish(Some(total)).unwrap());
                    let expected = &expected[m as usize * channels..];
                    assert_eq!(bits(&out), bits(expected), "{fi} -> {fo} resumed at {m}");
                }
            }
        }
    }
}

#[test]
fn rows_match_what_a_stream_applies() {
    for (fi, fo) in PAIRS {
        let b = bank(fi, fo, (1, 3));
        let input = Rng(7).noise(3 * b.row_len());
        let out = whole(&b, 1, &input, &[]);
        for (m, y) in out.iter().enumerate() {
            let row = b.row(m as u64).unwrap();
            assert_eq!(b.required_input(m as u64).start, row.left);
            assert_eq!(row.centre - row.left, b.past() as i128);
            let sum: f64 = (row.left..)
                .zip(&row.values)
                .filter_map(|(i, w)| Some(w * input.get(usize::try_from(i).ok()?)?))
                .sum();
            assert!((sum - y).abs() < 1e-14);
            assert!((row.values.iter().sum::<f64>() - 1.0).abs() < 1e-13);
        }
    }
}

#[test]
fn equal_rates_pass_through_unchanged() {
    let b = bank(48_000, 48_000, (0, 1));
    let input = [-0.0, 0.0, 0.1, -0.1, f64::MIN_POSITIVE, 1.5];
    let mut stream = Stream::new(Arc::clone(&b), 2, &[1.0, 1.0]).unwrap();
    assert_eq!(bits(&stream.push(&input).unwrap()), bits(&input));
    assert_eq!(stream.finish(Some(2)), Err(Error::InvalidEnd));
    assert_eq!(stream.finish(Some(3)), Ok(vec![]));
    let mut stream = Stream::resume(b, 2, 1, 1, &input[2..], &[]).unwrap();
    assert_eq!(bits(&stream.push(&[]).unwrap()), bits(&input[2..]));
}

#[test]
fn refused_calls_change_nothing() {
    let b = bank(44_100, 48_000, (0, 1));
    let input = Rng(3).noise(4000);
    let expected = whole(&b, 2, &input, &[]);
    let mut stream = Stream::new(Arc::clone(&b), 2, &[]).unwrap();
    let mut out = stream.push(&input[..1600]).unwrap();
    let before = stream.stats();
    // A later frame whose input lies entirely in the next block.
    let row = b.row(before.output_end + 400).unwrap();
    assert!(row.left >= 800);
    let mut huge = vec![0.0; 2400];
    for (i, w) in (row.left as usize - 800..).zip(&row.values) {
        huge[2 * i] = f64::MAX.copysign(*w);
    }
    let set = AtomicBool::new(true);
    assert_eq!(stream.push(&[0.0]), Err(Error::IncompleteFrame));
    assert_eq!(stream.push(&[0.0, f64::NAN]), Err(Error::NonFiniteSample));
    assert!(matches!(stream.push(&huge), Err(Error::NonFiniteOutput)));
    assert_eq!(
        stream.push_into(&input[1600..], &mut out, Some(&set)),
        Err(Error::Cancelled)
    );
    assert_eq!(
        stream.finish_into(None, &mut out, Some(&set)),
        Err(Error::Cancelled)
    );
    assert_eq!(
        stream.finish(Some(before.output_end - 1)),
        Err(Error::InvalidEnd)
    );
    assert_eq!(stream.stats(), before);
    assert_eq!(out.len() as u64, 2 * before.output_end);
    out.extend(stream.push(&input[1600..]).unwrap());
    out.extend(stream.finish(None).unwrap());
    assert_eq!(bits(&out), bits(&expected));
    assert_eq!(stream.push(&[]), Err(Error::Finished));
    assert_eq!(stream.finish(None), Err(Error::Finished));
    assert!(matches!(
        Stream::new(Arc::clone(&b), 0, &[]),
        Err(Error::InvalidChannels)
    ));
    assert!(matches!(
        Stream::resume(b, 2, 0, 1, &[], &[]),
        Err(Error::MissingContext)
    ));
}

#[test]
fn invalid_setups_are_refused() {
    for taps in [
        vec![],
        vec![0.0],
        vec![1.0, -1.0],
        vec![f64::NAN],
        vec![f64::MAX, f64::MAX],
        vec![1.0; 16_386],
    ] {
        assert!(matches!(
            Prototype::new(&taps, None),
            Err(Error::InvalidPrototype)
        ));
    }
    for delay in [-0.1, 1.0, f64::NAN] {
        assert!(matches!(
            Prototype::new(&[1.0], Some(delay)),
            Err(Error::InvalidDelay)
        ));
    }
    let scaled = Prototype::new(&[2.0, 4.0, 2.0], None).unwrap();
    assert_eq!(
        (scaled.taps(), scaled.delay()),
        (&[0.25, 0.5, 0.25][..], 1.0)
    );
    assert_eq!(Ratio::new(1, 0), Err(Error::InvalidRatio));
    let new = |fi, fo, start| PhaseBank::new(kernel(), fi, fo, start).map(|b| b.kind());
    assert_eq!(new(0, 1, Ratio::ZERO), Err(Error::Rate));
    assert_eq!(new(1, 768_001, Ratio::ZERO), Err(Error::Rate));
    assert_eq!(new(768_000, 1, Ratio::ZERO), Err(Error::TableLimit));
    let far = Ratio::new(1, i128::MAX).unwrap();
    assert_eq!(new(44_100, 48_000, far), Err(Error::PositionOverflow));
    // Every other row of this prototype sums to zero.
    let taps = Prototype::new(&[0.0, 1.0, 0.0], Some(0.0)).unwrap();
    let odd = Kernel::new(&taps).unwrap();
    let odd = PhaseBank::new(&odd, 44_100, 88_200, Ratio::ZERO);
    assert!(matches!(odd, Err(Error::InvalidRow)));
    let set = AtomicBool::new(true);
    assert!(matches!(
        Kernel::build(&taps, Some(&set)),
        Err(Error::Cancelled)
    ));
    let cancelled = PhaseBank::build(kernel(), 44_100, 48_000, Ratio::ZERO, Some(&set));
    assert!(matches!(cancelled, Err(Error::Cancelled)));
}

#[test]
fn quantizing_rounds_to_even_and_counts_clipping() {
    let lsb = 1.0 / 128.0;
    let q = quantize(
        &[
            0.5 * lsb,
            1.5 * lsb,
            -0.5 * lsb,
            -1.5 * lsb,
            1.0,
            -1.0,
            -1.1,
        ],
        8,
    )
    .unwrap();
    assert_eq!(
        (q.codes, q.clipped),
        (vec![0, 2, 0, -2, 127, -128, -128], 2)
    );
    let q = quantize(&[1.0 - 2.0_f64.powi(-31), -1.0], 32).unwrap();
    assert_eq!((q.codes, q.clipped), (vec![i32::MAX, i32::MIN], 0));
    assert_eq!(quantize(&[f64::MAX, -f64::MAX], 2).unwrap().codes, [1, -2]);
    assert_eq!(quantize(&[0.0], 1), Err(Error::OutputBits));
    assert_eq!(quantize(&[f64::INFINITY], 32), Err(Error::NonFiniteSample));
}
