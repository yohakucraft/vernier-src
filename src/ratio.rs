use crate::Error;

/// An exact fraction in lowest terms with a positive denominator.
///
/// Used for positions between two samples: the start phase of a [`PhaseBank`]
/// (in input samples) and the offset of a snapped segment (in output frames).
///
/// [`PhaseBank`]: crate::PhaseBank
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ratio {
    numerator: i128,
    denominator: i128,
}

impl Ratio {
    /// Zero.
    pub const ZERO: Self = Self {
        numerator: 0,
        denominator: 1,
    };

    /// Reduces `numerator / denominator`. The denominator must be positive.
    pub fn new(numerator: i128, denominator: i128) -> Result<Self, Error> {
        if denominator <= 0 {
            return Err(Error::InvalidRatio);
        }
        let g = gcd(numerator.rem_euclid(denominator), denominator);
        Ok(Self {
            numerator: numerator / g,
            denominator: denominator / g,
        })
    }

    /// Numerator in lowest terms.
    pub fn numerator(self) -> i128 {
        self.numerator
    }

    /// Denominator in lowest terms, always positive.
    pub fn denominator(self) -> i128 {
        self.denominator
    }
}

pub(crate) fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

pub(crate) fn ceil_div(n: i128, d: i128) -> i128 {
    n.div_euclid(d) + i128::from(n.rem_euclid(d) != 0)
}
