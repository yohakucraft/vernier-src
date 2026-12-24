//! Error measurement shared by `accuracy` and `sweep`.

use std::{f64::consts::FRAC_PI_2, sync::Arc};
use vernier_src::{PhaseBank, Stream};

/// A frequency as a fraction of the lower of the two sample rates.
pub type Tone = (i128, i128);

/// RMS of the output minus the expected tones, relative to the RMS of the input.
pub fn residual(
    bank: &Arc<PhaseBank>,
    tones: &[Tone],
    expected: bool,
) -> Result<f64, Box<dyn std::error::Error>> {
    let (fi, fo) = (bank.input_rate(), bank.output_rate());
    let low = i128::from(fi.min(fo));
    let count = tones.len() as f64;
    let value = |n: usize, rate: u32| -> f64 {
        let tones = (0..).zip(tones).map(|(i, &(num, den))| {
            // num / den * low * n / rate turns, from a start phase of i^2 / 30 turns.
            let den = den * i128::from(rate);
            sine(num * low * n as i128 * 30 + i * i * den, den * 30)
        });
        tones.sum::<f64>() / count
    };
    let input: Vec<f64> = (0..fi as usize / 4).map(|n| value(n, fi)).collect();
    let mut stream = Stream::new(Arc::clone(bank), 1, &[])?;
    let output = stream.push(&input)?;
    // The first frames still see the silence before the input.
    let settled = (bank.past() as f64 * f64::from(fo) / f64::from(fi)).ceil() as usize + 1;
    let rms = |sum: f64, n: usize| (sum / n as f64).sqrt();
    let error = output.iter().enumerate().skip(settled).map(|(m, y)| {
        let wanted = if expected { value(m, fo) } else { 0.0 };
        (y - wanted).powi(2)
    });
    let error = rms(error.sum(), output.len() - settled);
    let level = rms(input.iter().map(|x| x * x).sum(), input.len());
    Ok(20.0 * (error / level).log10())
}

/// Sine of `num / den` turns.
///
/// The angle is folded to an eighth of a turn in integers. As a plain `f64`, an angle
/// of thousands of turns is too coarse to measure errors below about -230 dB.
fn sine(num: i128, den: i128) -> f64 {
    let quarters = 4 * num.rem_euclid(den);
    let nearest = (2 * quarters + den) / (2 * den);
    let angle = (quarters - nearest * den) as f64 / den as f64 * FRAC_PI_2;
    match nearest % 4 {
        0 => angle.sin(),
        1 => angle.cos(),
        2 => -angle.sin(),
        _ => -angle.cos(),
    }
}
