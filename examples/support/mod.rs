//! A textbook Kaiser-window lowpass, so that there is something to run and measure.

/// Band edges are fractions of the lower Nyquist frequency.
pub fn lowpass(pass: f64, stop: f64, attenuation_db: f64) -> Vec<f64> {
    use std::f64::consts::PI;
    let beta = 0.1102 * (attenuation_db - 8.7);
    let transition = PI / 2.0 * (stop - pass);
    let half = ((attenuation_db - 7.95) / (2.285 * transition) / 2.0).ceil();
    // The lower Nyquist frequency is a quarter of the prototype's own sample rate.
    let cutoff = (pass + stop) / 2.0 * 0.25;
    (0..=2 * half as i32)
        .map(|i| {
            let t = f64::from(i) - half;
            let sinc = if t == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * t).sin() / (PI * t)
            };
            sinc * bessel_i0(beta * (1.0 - (t / half).powi(2)).max(0.0).sqrt())
        })
        .collect()
}

fn bessel_i0(x: f64) -> f64 {
    let (mut term, mut sum) = (1.0, 1.0);
    for k in 1..200 {
        term *= x * x / 4.0 / f64::from(k * k);
        sum += term;
    }
    sum
}
