use crate::{
    Error, Ratio,
    ratio::{ceil_div, gcd},
};

/// Largest value below 1.
const BELOW_ONE: f64 = f64::from_bits(1.0_f64.to_bits() - 1);

/// Maps an output frame number to an input position `start + m * p / q`,
/// where `p / q` is the reduced input/output rate ratio.
///
/// The integer part is computed without floating point, so the same frame number
/// always selects the same coefficients.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grid {
    p: u32,
    pub q: u32,
    /// Floor of the start phase.
    pub begin: i128,
    den: i128,
    fraction: i128,
    scaled: i128,
    period_den: i128,
    carry_at: i128,
}

impl Grid {
    pub fn new(input_rate: u32, output_rate: u32, start: Ratio) -> Result<Self, Error> {
        let g = gcd(i128::from(input_rate), i128::from(output_rate)) as u32;
        let (p, q) = (input_rate / g, output_rate / g);
        let den = start.denominator();
        let begin = start.numerator().div_euclid(den);
        // Keeps every later sum with a u64 frame number inside i128.
        i64::try_from(begin).map_err(|_| Error::PositionOverflow)?;
        let period_den = den
            .checked_mul(i128::from(q))
            .filter(|v| *v <= i128::MAX / 2)
            .ok_or(Error::PositionOverflow)?;
        let fraction = start.numerator().rem_euclid(den);
        let scaled = fraction * i128::from(q);
        Ok(Self {
            p,
            q,
            begin,
            den,
            fraction,
            scaled,
            period_den,
            carry_at: ceil_div(period_den - scaled, den),
        })
    }

    /// Integer centre and fraction in `[0, 1)` for output frame `m`.
    ///
    /// `periodic` rounds the exact fraction once, which is what a table with one
    /// row per phase is built from. The other form is cheaper and is used when the
    /// fraction only selects a position between stored rows.
    pub fn position(self, m: u64, periodic: bool) -> (i128, f64) {
        let (p, q) = (u64::from(self.p), u64::from(self.q));
        let (periods, r) = (m / q, m % q);
        let (whole, rest) = (r * p / q, r * p % q);
        let carry = i128::from(i128::from(rest) >= self.carry_at);
        let centre = i128::from(periods) * i128::from(p) + i128::from(whole) + self.begin + carry;
        let fraction = if periodic {
            let num = self.scaled + i128::from(rest) * self.den - carry * self.period_den;
            num as f64 / self.period_den as f64
        } else {
            rest as f64 / q as f64 + self.fraction as f64 / self.den as f64 - carry as f64
        };
        (centre, fraction.clamp(0.0, BELOW_ONE))
    }

    /// `floor((n - start) * q / p)`, but not below zero.
    pub fn frames_floor(self, n: i128) -> Result<u64, Error> {
        let whole = (n - self.begin) * i128::from(self.q);
        clamp_count((whole - ceil_div(self.scaled, self.den)).div_euclid(i128::from(self.p)))
    }

    /// Number of output frames before position `n`: `ceil((n - start) * q / p)`.
    pub fn frames_ceil(self, n: i128) -> Result<u64, Error> {
        let whole = (n - self.begin) * i128::from(self.q);
        clamp_count(ceil_div(whole - self.scaled / self.den, i128::from(self.p)))
    }
}

fn clamp_count(count: i128) -> Result<u64, Error> {
    u64::try_from(count.max(0)).map_err(|_| Error::PositionOverflow)
}
