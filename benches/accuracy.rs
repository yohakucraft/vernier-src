//! Converts tones and compares the result with the same tones computed at the output rate.
mod measure;
#[path = "../examples/support/mod.rs"]
mod support;

use measure::residual;
use std::sync::Arc;
use vernier_src::{Kernel, PhaseBank, Prototype, Ratio};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let prototype = Prototype::new(&support::lowpass(0.9, 1.0, 180.0), None)?;
    let kernel = Kernel::new(&prototype)?;
    println!("prototype: {} taps\n", prototype.taps().len());
    println!("| Input | Output | Table | Passband error | Worst rejected tone |");
    println!("|---:|---:|---|---:|---:|");
    for (fi, fo) in [
        (44_100, 48_000),
        (48_000, 44_100),
        (44_100, 96_000),
        (96_000, 44_100),
        (192_000, 48_000),
        (44_099, 48_001),
        (48_001, 44_099),
    ] {
        let bank = Arc::new(PhaseBank::new(&kernel, fi, fo, Ratio::ZERO)?);
        // 0.06 to 0.9 of the lower Nyquist frequency.
        let tones: Vec<_> = (1..=15).map(|i| (3 * i, 100)).collect();
        let pass = residual(&bank, &tones, true)?;
        // 50 tones between the two Nyquist frequencies, which only exist when the rate goes down.
        let (low, high) = (i128::from(fi.min(fo)), i128::from(fi));
        let mut stop = f64::NEG_INFINITY;
        for i in 0..50 {
            let tone = (100 * low + (high - low) * (2 * i + 1), 200 * low);
            if high > low {
                stop = stop.max(residual(&bank, &[tone], false)?);
            }
        }
        let stop = if high > low {
            format!("{stop:.1} dB")
        } else {
            "-".into()
        };
        println!(
            "| {fi} | {fo} | {:?} | {pass:.1} dB | {stop} |",
            bank.kind()
        );
    }
    Ok(())
}
