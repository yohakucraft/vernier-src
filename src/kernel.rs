use std::sync::atomic::AtomicBool;

use crate::{Error, Prototype, check_cancel, dot, zeroed};

/// Table points per prototype tap.
const SPLIT: usize = 256;
/// Half width of the interpolating window in taps.
pub(crate) const RADIUS: usize = 30;
const BETA: f64 = 25.0;
/// Zeros before and after the table so that six-point interpolation can overrun.
const PAD_LEFT: usize = 3;
const PAD_RIGHT: usize = 4;

/// The prototype as a function of continuous time, stored as a dense table.
///
/// It depends on the prototype only and can be shared by banks of any rate pair.
#[derive(Debug)]
pub struct Kernel {
    table: Vec<f64>,
    taps: usize,
    delay: f64,
}

impl Kernel {
    /// Interpolates the prototype with a Kaiser-windowed sinc.
    pub fn new(prototype: &Prototype) -> Result<Self, Error> {
        Self::build(prototype, None)
    }

    /// Same as [`Kernel::new`], but gives up with [`Error::Cancelled`] once the flag is set.
    pub fn build(prototype: &Prototype, cancel: Option<&AtomicBool>) -> Result<Self, Error> {
        check_cancel(cancel)?;
        let taps = prototype.taps();
        let window = window(cancel)?;
        let mut table = zeroed((taps.len() - 1) * SPLIT + window.len() + PAD_LEFT + PAD_RIGHT)?;
        for (n, &tap) in taps.iter().enumerate() {
            check_cancel(cancel)?;
            let at = PAD_LEFT + n * SPLIT;
            dot::add_scaled(&mut table[at..at + window.len()], &window, tap);
        }
        if table.iter().any(|v| !v.is_finite()) {
            return Err(Error::InvalidPrototype);
        }
        Ok(Self {
            table,
            taps: taps.len(),
            delay: prototype.delay(),
        })
    }

    pub(crate) fn taps(&self) -> usize {
        self.taps
    }

    pub(crate) fn delay(&self) -> f64 {
        self.delay
    }

    /// Fills `row` with the kernel sampled every `scale` taps and scales it to a sum of 1.
    ///
    /// `row[past]` is the coefficient of the input sample at the integer centre and
    /// `phase` is the distance from there to the output time, in input samples.
    pub(crate) fn sample_row(
        &self,
        row: &mut [f64],
        phase: f64,
        scale: f64,
        past: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), Error> {
        for (i, value) in row.iter_mut().enumerate() {
            if i % 512 == 0 {
                check_cancel(cancel)?;
            }
            let offset = i as f64 - past as f64;
            let x = ((phase - offset) * scale + self.delay + RADIUS as f64) * SPLIT as f64
                + PAD_LEFT as f64;
            let base = x.floor();
            let first = base as i64 - 2;
            *value = lagrange6(x - base)
                .into_iter()
                .zip(first..)
                .filter_map(|(weight, at)| Some(weight * self.table.get(at as usize)?))
                .fold(0.0, |sum, v| sum + v);
        }
        let sum: f64 = row.iter().sum();
        if !sum.is_finite() || sum.abs() < 1e-12 {
            return Err(Error::InvalidRow);
        }
        for v in row {
            *v /= sum;
            if !v.is_finite() {
                return Err(Error::InvalidRow);
            }
        }
        Ok(())
    }
}

/// Kaiser-windowed sinc, `SPLIT` points per tap, with each phase scaled to a sum of 1.
fn window(cancel: Option<&AtomicBool>) -> Result<Vec<f64>, Error> {
    let mut w = zeroed(2 * RADIUS * SPLIT + 1)?;
    let mut total = [0.0; SPLIT];
    let base = bessel_i0(BETA);
    for (i, value) in w.iter_mut().enumerate() {
        if i % 256 == 0 {
            check_cancel(cancel)?;
        }
        let tau = i as f64 / SPLIT as f64 - RADIUS as f64;
        *value = if i == RADIUS * SPLIT {
            1.0
        } else if i % SPLIT == 0 {
            0.0
        } else {
            let angle = std::f64::consts::PI * tau;
            let rel = tau / RADIUS as f64;
            (angle.sin() / angle) * bessel_i0(BETA * (1.0 - rel * rel).max(0.0).sqrt()) / base
        };
        total[i % SPLIT] += *value;
    }
    for (i, v) in w.iter_mut().enumerate() {
        *v /= total[i % SPLIT];
    }
    Ok(w)
}

/// Modified Bessel function of order 0 by its power series. Used for `0 <= x <= BETA` only.
fn bessel_i0(x: f64) -> f64 {
    let t = x * x * 0.25;
    let (mut term, mut sum) = (1.0, 1.0);
    for k in 1..=128 {
        term *= t / f64::from(k * k);
        let next = sum + term;
        if next == sum {
            break;
        }
        sum = next;
    }
    sum
}

/// Weights of six-point Lagrange interpolation at `z` for points at -2, -1, 0, 1, 2, 3.
pub(crate) fn lagrange6(z: f64) -> [f64; 6] {
    let (a, b, c, d, e, f) = (z + 2.0, z + 1.0, z, z - 1.0, z - 2.0, z - 3.0);
    [
        b * c * d * e * f / -120.0,
        a * c * d * e * f / 24.0,
        a * b * d * e * f / -12.0,
        a * b * c * e * f / 12.0,
        a * b * c * d * f / -24.0,
        a * b * c * d * e / 120.0,
    ]
}
