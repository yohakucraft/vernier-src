//! Vernier SRC: linear PCM sample rate conversion.
//!
//! Two parts that can be used separately:
//!
//! - **Conversion.** One FIR [`Prototype`], given on a grid of twice the lower
//!   sample rate, is turned into a continuous [`Kernel`]. A [`PhaseBank`] samples
//!   that kernel for one rate pair, and a [`Stream`] applies it block by block.
//!   Any integer rate pair works as long as the table stays within its size limit,
//!   and the output does not depend on how the input is split into blocks.
//! - **Clock.** [`SnapClock`] decides which output frame belongs to which segment
//!   when segments of different sample rates follow each other. It counts in exact
//!   rational time and never sees any audio.
//!
//! No filter is built in: the caller supplies the prototype.
#![deny(unsafe_code)]

mod bank;
mod clock;
mod dot;
mod grid;
mod kernel;
mod pcm;
mod prototype;
mod ratio;
mod stream;

pub use bank::{PhaseBank, Row, TableKind};
pub use clock::{ClockError, SegmentPlan, SegmentStart, SnapClock};
pub use kernel::Kernel;
pub use pcm::{Quantized, quantize};
pub use prototype::Prototype;
pub use ratio::Ratio;
pub use stream::{Stream, StreamStats};

use std::sync::atomic::{AtomicBool, Ordering};

/// Highest accepted sample rate in Hz. The lowest is 1.
pub const MAX_RATE: u32 = 768_000;

/// Reasons a conversion cannot be set up or continued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A sample rate is outside `1..=MAX_RATE`.
    Rate,
    /// The prototype is empty, too long, not finite, or sums to zero.
    InvalidPrototype,
    /// The reference delay lies outside the prototype.
    InvalidDelay,
    /// A ratio has a denominator that is not positive.
    InvalidRatio,
    /// The coefficient table would exceed the size limit.
    TableLimit,
    /// A coefficient row does not have a usable DC sum.
    InvalidRow,
    /// The channel count is zero or too large.
    InvalidChannels,
    /// The number of samples is not a multiple of the channel count.
    IncompleteFrame,
    /// An input sample is NaN or infinite.
    NonFiniteSample,
    /// An output sample overflowed.
    NonFiniteOutput,
    /// A frame position does not fit the integer range in use.
    PositionOverflow,
    /// Memory could not be reserved.
    Capacity,
    /// Input needed for the requested position was not supplied.
    MissingContext,
    /// The requested end contradicts what has already been returned.
    InvalidEnd,
    /// The stream has already been finished.
    Finished,
    /// The output word length is outside `2..=32`.
    OutputBits,
    /// The cancel flag was set.
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Rate => "sample rate is out of range",
            Self::InvalidPrototype => "prototype is empty, too long, not finite, or sums to zero",
            Self::InvalidDelay => "reference delay lies outside the prototype",
            Self::InvalidRatio => "denominator must be positive",
            Self::TableLimit => "coefficient table would exceed the size limit",
            Self::InvalidRow => "a coefficient row has no usable DC sum",
            Self::InvalidChannels => "channel count is zero or too large",
            Self::IncompleteFrame => "sample count is not a multiple of the channel count",
            Self::NonFiniteSample => "input sample is not finite",
            Self::NonFiniteOutput => "output sample is not finite",
            Self::PositionOverflow => "frame position is out of range",
            Self::Capacity => "memory could not be reserved",
            Self::MissingContext => "input for the requested position is missing",
            Self::InvalidEnd => "requested end contradicts the output already returned",
            Self::Finished => "stream is already finished",
            Self::OutputBits => "output word length must be 2 to 32 bits",
            Self::Cancelled => "cancelled",
        })
    }
}

impl std::error::Error for Error {}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

fn valid_rate(rate: u32) -> bool {
    (1..=MAX_RATE).contains(&rate)
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), Error> {
    match cancel {
        Some(flag) if flag.load(Ordering::Relaxed) => Err(Error::Cancelled),
        _ => Ok(()),
    }
}

fn zeroed(len: usize) -> Result<Vec<f64>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| Error::Capacity)?;
    v.resize(len, 0.0);
    Ok(v)
}
