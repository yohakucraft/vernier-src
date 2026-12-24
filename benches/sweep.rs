//! Converts one tone at a time and prints, as CSV, how far each result is from the ideal one.
//!
//! The ideal keeps a tone below the lower Nyquist frequency as it is and removes one above it.
mod measure;
#[path = "../examples/support/mod.rs"]
mod support;

use std::sync::Arc;
use vernier_src::{Kernel, PhaseBank, Prototype, Ratio};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let prototype = Prototype::new(&support::lowpass(0.9, 1.0, 180.0), None)?;
    let kernel = Kernel::new(&prototype)?;
    println!("input_hz,output_hz,table,tone_hz,tone_over_lower_nyquist,error_db");
    for (fi, fo) in [(44_100, 48_000), (96_000, 44_100), (48_001, 44_099)] {
        let bank = Arc::new(PhaseBank::new(&kernel, fi, fo, Ratio::ZERO)?);
        let nyquist = f64::from(fi.min(fo)) / 2.0;
        // Steps of 0.01 that never land on a Nyquist frequency.
        for i in 0.. {
            let position = f64::from(2 * i + 1) / 200.0;
            let tone = position * nyquist;
            if tone >= f64::from(fi) / 2.0 {
                break;
            }
            let fraction = (i128::from(2 * i + 1), 400);
            let error = measure::residual(&bank, &[fraction], position < 1.0)?;
            println!(
                "{fi},{fo},{:?},{tone:.4},{position:.3},{error:.2}",
                bank.kind()
            );
        }
    }
    Ok(())
}
