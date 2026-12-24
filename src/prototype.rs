use crate::Error;

const MAX_TAPS: usize = 16_385;

/// A lowpass FIR on a grid of twice the lower of the two sample rates.
///
/// On this grid the lower Nyquist frequency is 0.25 cycles per tap. One prototype
/// serves every rate pair, because the grid follows the lower rate.
#[derive(Debug, Clone)]
pub struct Prototype {
    taps: Vec<f64>,
    delay: f64,
}

impl Prototype {
    /// Checks the taps and scales them to a DC gain of 1.
    ///
    /// `delay` is the tap position that should line up with the output time. When it
    /// is `None`, the centre of gravity of the taps is used, which is the middle of a
    /// symmetric filter.
    pub fn new(taps: &[f64], delay: Option<f64>) -> Result<Self, Error> {
        if !(1..=MAX_TAPS).contains(&taps.len()) || taps.iter().any(|v| !v.is_finite()) {
            return Err(Error::InvalidPrototype);
        }
        let sum: f64 = taps.iter().sum();
        if !sum.is_finite() || sum.abs() < 1e-12 {
            return Err(Error::InvalidPrototype);
        }
        let taps: Vec<_> = taps.iter().map(|v| v / sum).collect();
        if taps.iter().any(|v| !v.is_finite()) {
            return Err(Error::InvalidPrototype);
        }
        let delay =
            delay.unwrap_or_else(|| taps.iter().enumerate().map(|(i, &v)| i as f64 * v).sum());
        if !delay.is_finite() || !(0.0..=(taps.len() - 1) as f64).contains(&delay) {
            return Err(Error::InvalidDelay);
        }
        Ok(Self { taps, delay })
    }

    /// Taps after scaling.
    pub fn taps(&self) -> &[f64] {
        &self.taps
    }

    /// Reference delay in taps.
    pub fn delay(&self) -> f64 {
        self.delay
    }
}
