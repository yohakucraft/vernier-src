//! Conversion speed on one thread, as a multiple of real time. Nothing is played or written.
#[path = "../examples/support/mod.rs"]
mod support;

use std::{hint::black_box, sync::Arc, time::Instant};
use vernier_src::{Kernel, PhaseBank, Prototype, Ratio, Stream};

const SECONDS: f64 = 0.5;
const TRIALS: usize = 7;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let prototype = Prototype::new(&support::lowpass(0.9, 1.0, 180.0), None)?;
    let started = Instant::now();
    let kernel = Kernel::new(&prototype)?;
    let ms = started.elapsed().as_secs_f64() * 1e3;
    println!(
        "prototype: {} taps, kernel: {ms:.1} ms",
        prototype.taps().len()
    );
    println!("| Input | Output | Table | Coefficients | Setup | Mono | Stereo | 6 channels |");
    println!("|---:|---:|---|---:|---:|---:|---:|---:|");
    for (fi, fo) in [
        (44_100, 48_000),
        (48_000, 44_100),
        (96_000, 44_100),
        (44_100, 192_000),
        (192_000, 44_100),
        (44_100, 768_000),
        (768_000, 44_100),
        (44_099, 48_001),
    ] {
        let started = Instant::now();
        let bank = Arc::new(PhaseBank::new(&kernel, fi, fo, Ratio::ZERO)?);
        let setup = started.elapsed().as_secs_f64() * 1e3;
        print!(
            "| {fi} | {fo} | {:?} | {} | {setup:.1} ms |",
            bank.kind(),
            bank.table_len()
        );
        for channels in [1, 2, 6] {
            print!(" {:.0}x |", speed(&bank, channels)?);
        }
        println!();
    }
    Ok(())
}

/// Median over the trials.
fn speed(bank: &Arc<PhaseBank>, channels: usize) -> Result<f64, vernier_src::Error> {
    let samples = (f64::from(bank.input_rate()) * SECONDS) as usize * channels;
    let input: Vec<f64> = (0..samples)
        .map(|i| 0.3 * (i as f64 * 0.01).sin())
        .collect();
    let mut out = Vec::new();
    let mut times = [0.0; TRIALS];
    for time in &mut times {
        let started = Instant::now();
        let mut stream = Stream::new(Arc::clone(bank), channels, &[])?;
        for block in input.chunks(1024 * channels) {
            out.clear();
            stream.push_into(black_box(block), &mut out, None)?;
            black_box(&out);
        }
        out.clear();
        stream.finish_into(None, &mut out, None)?;
        black_box(&out);
        *time = started.elapsed().as_secs_f64();
    }
    times.sort_by(f64::total_cmp);
    Ok(SECONDS / times[TRIALS / 2])
}
