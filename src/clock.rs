//! Frame ownership across segments. Works on frame counts only, never on audio.

use std::ops::Range;

use crate::{Ratio, ratio::gcd, valid_rate};

/// Reasons a clock operation is refused. The clock stays unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClockError {
    /// The rate is out of range or belongs to the other kind of segment.
    Rate,
    /// The exact time no longer fits the integer range in use.
    Overflow,
    /// A conversion has begun and must be finished first.
    ConversionPending,
    /// No conversion has begun.
    NoConversion,
    /// The rate differs from the one announced when the last segment ended.
    UnexpectedRate,
    /// The segment would not start where the last one ended.
    BoundaryMismatch,
    /// The last segment was declared final.
    Finished,
    /// The track lengths do not add up to the segment.
    InvalidTrackLengths,
    /// Memory could not be reserved.
    Capacity,
}

impl std::fmt::Display for ClockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Rate => "sample rate is out of range or not valid for this segment",
            Self::Overflow => "exact time is out of range",
            Self::ConversionPending => "a conversion is still open",
            Self::NoConversion => "no conversion is open",
            Self::UnexpectedRate => "sample rate differs from the one announced",
            Self::BoundaryMismatch => "segment does not start where the last one ended",
            Self::Finished => "the last segment was final",
            Self::InvalidTrackLengths => "track lengths do not add up to the segment",
            Self::Capacity => "memory could not be reserved",
        })
    }
}

impl std::error::Error for ClockError {}

/// Exact elapsed time in output frames, `whole + num / den` with `0 <= num < den`.
///
/// Keeping the whole part apart keeps `den` small: it only grows with the variety
/// of rates, not with the length of the audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Elapsed {
    whole: u64,
    num: i128,
    den: i128,
}

impl Elapsed {
    const ZERO: Self = Self {
        whole: 0,
        num: 0,
        den: 1,
    };

    /// Adds `frames` at `rate`, measured on the output clock.
    fn add(self, frames: u64, rate: u32, output_rate: u32) -> Result<Self, ClockError> {
        let amount = u128::from(frames) * u128::from(output_rate);
        let whole = u64::try_from(amount / u128::from(rate))
            .ok()
            .and_then(|v| self.whole.checked_add(v))
            .ok_or(ClockError::Overflow)?;
        let rest = (amount % u128::from(rate)) as i128;
        let g = gcd(rest, i128::from(rate));
        let (p, q) = (rest / g, i128::from(rate) / g);
        let common = gcd(self.den, q);
        let den = (self.den / common)
            .checked_mul(q)
            .ok_or(ClockError::Overflow)?;
        // Both terms are below `den`, so compare before adding to stay in range.
        let left = self.num * (q / common);
        let right = p * (self.den / common);
        let carry = left >= den - right;
        let num = if carry {
            left - (den - right)
        } else {
            left + right
        };
        let g = gcd(num, den);
        Ok(Self {
            whole: whole
                .checked_add(u64::from(carry))
                .ok_or(ClockError::Overflow)?,
            num: num / g,
            den: den / g,
        })
    }

    fn ceil(self) -> Result<u64, ClockError> {
        self.whole
            .checked_add(u64::from(self.num != 0))
            .ok_or(ClockError::Overflow)
    }

    /// Nearest frame; a tie goes to the later one.
    fn nearest(self) -> Result<u64, ClockError> {
        self.whole
            .checked_add(u64::from(self.num >= self.den - self.num))
            .ok_or(ClockError::Overflow)
    }

    /// `frame - self`, where `frame` must be the floor or the ceiling of `self`.
    fn offset_to(self, frame: u64) -> Result<Ratio, ClockError> {
        let num = if frame == self.whole {
            -self.num
        } else if self.whole.checked_add(1) == Some(frame) && self.num != 0 {
            self.den - self.num
        } else {
            return Err(ClockError::BoundaryMismatch);
        };
        Ratio::new(num, self.den).map_err(|_| ClockError::Overflow)
    }
}

/// `offset * rate / output_rate`, reduced before multiplying.
fn to_input_samples(offset: Ratio, rate: u32, output_rate: u32) -> Result<Ratio, ClockError> {
    let (mut n, mut d) = (offset.numerator(), offset.denominator());
    let g = gcd(i128::from(rate), i128::from(output_rate));
    let (mut p, mut q) = (i128::from(rate) / g, i128::from(output_rate) / g);
    let g = gcd(n.rem_euclid(q), q);
    n /= g;
    q /= g;
    let g = gcd(d, p);
    d /= g;
    p /= g;
    let n = n.checked_mul(p).ok_or(ClockError::Overflow)?;
    let d = d.checked_mul(q).ok_or(ClockError::Overflow)?;
    Ratio::new(n, d).map_err(|_| ClockError::Overflow)
}

/// Where a segment starts. Known before its length and the next rate are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentStart {
    rate: u32,
    output_rate: u32,
    first: u64,
    phase: Ratio,
    snap_offset: Ratio,
    elapsed: Elapsed,
}

impl SegmentStart {
    /// Sample rate of the segment.
    pub fn rate(self) -> u32 {
        self.rate
    }

    /// Sample rate of the output.
    pub fn output_rate(self) -> u32 {
        self.output_rate
    }

    /// First output frame.
    pub fn first(self) -> u64 {
        self.first
    }

    /// Position of the first output frame in input samples, for [`PhaseBank::new`].
    ///
    /// [`PhaseBank::new`]: crate::PhaseBank::new
    pub fn phase(self) -> Ratio {
        self.phase
    }

    /// How far a segment at the output rate was moved to reach a whole frame, in
    /// output frames. Zero for a converted segment.
    pub fn snap_offset(self) -> Ratio {
        self.snap_offset
    }

    /// Output frame where the track boundary after `input_frames` falls, for tracks
    /// joined into one segment.
    ///
    /// The end of the segment is not known here and may still come earlier. The
    /// final spans come from [`SegmentPlan::track_spans`].
    pub fn boundary_at(self, input_frames: u64) -> Result<u64, ClockError> {
        if input_frames == 0 {
            return Ok(self.first);
        }
        let boundary = if self.rate == self.output_rate {
            self.first
                .checked_add(input_frames)
                .ok_or(ClockError::Overflow)?
        } else {
            self.elapsed
                .add(input_frames, self.rate, self.output_rate)?
                .ceil()?
        };
        Ok(boundary.max(self.first))
    }
}

/// The output frames owned by one segment. Later clock operations do not change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentPlan {
    start: SegmentStart,
    input_frames: u64,
    end: u64,
}

impl SegmentPlan {
    /// Where the segment starts.
    pub fn start(self) -> SegmentStart {
        self.start
    }

    /// Input frames in the segment.
    pub fn input_frames(self) -> u64 {
        self.input_frames
    }

    /// Output frame after the last one.
    pub fn end(self) -> u64 {
        self.end
    }

    /// Number of output frames.
    pub fn output_frames(self) -> u64 {
        self.end - self.start.first
    }

    /// Splits the segment into tracks of the given lengths in input frames.
    ///
    /// The spans touch and cover the segment exactly. A very short track may own no
    /// frame at all.
    pub fn track_spans(self, lengths: &[u64]) -> Result<Vec<Range<u64>>, ClockError> {
        let total = lengths
            .iter()
            .try_fold(0_u64, |sum, &n| sum.checked_add(n))
            .ok_or(ClockError::Overflow)?;
        if lengths.is_empty() || total != self.input_frames {
            return Err(ClockError::InvalidTrackLengths);
        }
        let mut spans = Vec::new();
        spans
            .try_reserve_exact(lengths.len())
            .map_err(|_| ClockError::Capacity)?;
        let (mut inputs, mut from) = (0, self.start.first);
        for (i, &n) in lengths.iter().enumerate() {
            inputs += n;
            let to = if i + 1 == lengths.len() {
                self.end
            } else {
                self.start.boundary_at(inputs)?.min(self.end)
            };
            spans.push(from..to);
            from = to;
        }
        Ok(spans)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Any,
    Rate(u32),
    Finished,
}

/// Assigns output frames to segments of varying sample rate at a fixed output rate.
///
/// Consecutive tracks of the same rate form one segment. A segment at the output
/// rate is moved to the nearest whole frame so that its samples can be copied
/// unchanged. Every other segment is converted with a start phase that keeps it at
/// its exact time. Offsets never accumulate, and no frame is lost or owned twice.
///
/// The end of a converted segment depends on what follows, so it is decided when
/// the segment ends, not when it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapClock {
    output_rate: u32,
    elapsed: Elapsed,
    assigned: u64,
    open: Option<SegmentStart>,
    next: Next,
}

impl SnapClock {
    /// Starts at output frame 0.
    pub fn new(output_rate: u32) -> Result<Self, ClockError> {
        if !valid_rate(output_rate) {
            return Err(ClockError::Rate);
        }
        Ok(Self {
            output_rate,
            elapsed: Elapsed::ZERO,
            assigned: 0,
            open: None,
            next: Next::Any,
        })
    }

    /// Sample rate of the output.
    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    /// Output frames assigned so far.
    pub fn assigned(&self) -> u64 {
        self.assigned
    }

    /// Exact elapsed time in output frames: whole part and remainder in `[0, 1)`.
    pub fn elapsed(&self) -> (u64, Ratio) {
        let rest = Ratio::new(self.elapsed.num, self.elapsed.den);
        (self.elapsed.whole, rest.unwrap_or(Ratio::ZERO))
    }

    /// Returns to output frame 0.
    pub fn reset(&mut self) {
        self.elapsed = Elapsed::ZERO;
        self.assigned = 0;
        self.open = None;
        self.next = Next::Any;
    }

    fn check_next(&self, rate: u32) -> Result<(), ClockError> {
        match self.next {
            Next::Any => Ok(()),
            Next::Rate(r) if r == rate => Ok(()),
            Next::Rate(_) => Err(ClockError::UnexpectedRate),
            Next::Finished => Err(ClockError::Finished),
        }
    }

    /// Opens a converted segment. Its length need not be known yet.
    pub fn begin_conversion(&mut self, rate: u32) -> Result<SegmentStart, ClockError> {
        if !valid_rate(rate) || rate == self.output_rate {
            return Err(ClockError::Rate);
        }
        if self.open.is_some() {
            return Err(ClockError::ConversionPending);
        }
        self.check_next(rate)?;
        let offset = self.elapsed.offset_to(self.assigned)?;
        let start = SegmentStart {
            rate,
            output_rate: self.output_rate,
            first: self.assigned,
            phase: to_input_samples(offset, rate, self.output_rate)?,
            snap_offset: Ratio::ZERO,
            elapsed: self.elapsed,
        };
        self.open = Some(start);
        Ok(start)
    }

    /// Closes the open segment. `next_rate` is the rate that follows, or `None` at the
    /// end of the sequence. Join tracks of equal rate into one segment instead of
    /// closing in between.
    pub fn finish_conversion(
        &mut self,
        input_frames: u64,
        next_rate: Option<u32>,
    ) -> Result<SegmentPlan, ClockError> {
        let start = self.open.ok_or(ClockError::NoConversion)?;
        if next_rate.is_some_and(|r| !valid_rate(r)) {
            return Err(ClockError::Rate);
        }
        let elapsed = self
            .elapsed
            .add(input_frames, start.rate, self.output_rate)?;
        let end = match next_rate {
            Some(r) if r == self.output_rate => elapsed.nearest()?,
            Some(_) => elapsed.whole.max(start.first),
            None => elapsed.ceil()?.max(start.first),
        };
        if end < start.first {
            return Err(ClockError::BoundaryMismatch);
        }
        self.elapsed = elapsed;
        self.assigned = end;
        self.open = None;
        self.next = next_rate.map_or(Next::Finished, Next::Rate);
        Ok(SegmentPlan {
            start,
            input_frames,
            end,
        })
    }

    /// Adds a segment at the output rate. Copy its samples; do not convert them.
    pub fn append_native(&mut self, input_frames: u64) -> Result<SegmentPlan, ClockError> {
        if self.open.is_some() {
            return Err(ClockError::ConversionPending);
        }
        let first = self.elapsed.nearest()?;
        if first != self.assigned {
            return Err(ClockError::BoundaryMismatch);
        }
        self.check_next(self.output_rate)?;
        let start = SegmentStart {
            rate: self.output_rate,
            output_rate: self.output_rate,
            first,
            phase: Ratio::ZERO,
            snap_offset: self.elapsed.offset_to(first)?,
            elapsed: self.elapsed,
        };
        let elapsed = self
            .elapsed
            .add(input_frames, self.output_rate, self.output_rate)?;
        let end = first
            .checked_add(input_frames)
            .ok_or(ClockError::Overflow)?;
        self.elapsed = elapsed;
        self.assigned = end;
        self.next = Next::Any;
        Ok(SegmentPlan {
            start,
            input_frames,
            end,
        })
    }

    /// Adds a whole segment whose length and successor are already known.
    pub fn advance(
        &mut self,
        rate: u32,
        input_frames: u64,
        next_rate: Option<u32>,
    ) -> Result<SegmentPlan, ClockError> {
        if next_rate.is_some_and(|r| !valid_rate(r)) {
            return Err(ClockError::Rate);
        }
        if rate == self.output_rate {
            return self.append_native(input_frames);
        }
        let mut trial = self.clone();
        trial.begin_conversion(rate)?;
        let plan = trial.finish_conversion(input_frames, next_rate)?;
        *self = trial;
        Ok(plan)
    }
}
