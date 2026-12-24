use std::sync::{Arc, atomic::AtomicBool};

use crate::{Error, PhaseBank, TableKind, check_cancel, dot, zeroed};

/// Output frames computed side by side.
const BATCH: usize = 4;
/// Output frames between two looks at the cancel flag. A multiple of `BATCH`.
const CANCEL_INTERVAL: u64 = 16;
/// Input samples kept beyond what the next output frame needs.
const HISTORY_GUARD: i128 = 3;

/// Counters of a [`Stream`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StreamStats {
    /// Input frames received, counted from the start of the segment.
    pub input_end: u64,
    /// Number of the next output frame, counted from the start of the segment.
    pub output_end: u64,
    /// Output frames returned by this stream, not counting any before a resume.
    pub returned_frames: u64,
    /// Largest absolute output sample.
    pub sample_peak: f64,
    /// Largest number of input frames held at once.
    pub max_buffer_frames: usize,
}

/// Converts one segment block by block. Samples are interleaved `f64`.
///
/// Splitting the input differently gives bit-identical output. A call that returns
/// an error leaves the stream and the output vector as they were, so it can be
/// repeated with other data.
#[derive(Debug)]
pub struct Stream {
    bank: Arc<PhaseBank>,
    /// Input position of the first frame in `history`.
    origin: i128,
    /// Input still needed, one vector per channel, all of the same length.
    history: Vec<Vec<f64>>,
    stats: StreamStats,
    finished: bool,
}

impl Stream {
    /// Starts at output frame 0.
    ///
    /// `before` holds the frames right before the segment. Positions it does not
    /// reach are treated as silence, and frames that are not needed are ignored.
    pub fn new(bank: Arc<PhaseBank>, channels: usize, before: &[f64]) -> Result<Self, Error> {
        check_channels(channels)?;
        count_frames(before, channels)?;
        let lead = if bank.kind() == TableKind::Identity {
            0
        } else {
            bank.past() as i128 + (-bank.grid.begin).max(0) + HISTORY_GUARD
        };
        Self::start_at(bank, channels, 0, (0, &[]), before, -lead)
    }

    /// Starts at output frame `first_output` of a segment.
    ///
    /// `context` holds consecutive input from position `context_start`, which must not
    /// be later than the first input position that frame needs (see
    /// [`PhaseBank::required_input`]). Continue with [`Stream::push`] right after it.
    /// `before` is the same as in [`Stream::new`].
    pub fn resume(
        bank: Arc<PhaseBank>,
        channels: usize,
        first_output: u64,
        context_start: u64,
        context: &[f64],
        before: &[f64],
    ) -> Result<Self, Error> {
        check_channels(channels)?;
        count_frames(context, channels)?;
        count_frames(before, channels)?;
        let left = bank.required_input(first_output).start;
        if i128::from(context_start) > left.max(0) {
            return Err(Error::MissingContext);
        }
        let origin = left.min(i128::from(context_start));
        let context = (context_start, context);
        Self::start_at(bank, channels, first_output, context, before, origin)
    }

    fn start_at(
        bank: Arc<PhaseBank>,
        channels: usize,
        first_output: u64,
        (context_start, context): (u64, &[f64]),
        before: &[f64],
        origin: i128,
    ) -> Result<Self, Error> {
        let lead =
            usize::try_from(i128::from(context_start) - origin).map_err(|_| Error::Capacity)?;
        let known = lead.min(before.len() / channels);
        let mut history = Vec::new();
        history
            .try_reserve_exact(channels)
            .map_err(|_| Error::Capacity)?;
        for _ in 0..channels {
            history.push(zeroed(lead - known)?);
        }
        append(&mut history, &before[before.len() - known * channels..])?;
        append(&mut history, context)?;
        let input_end = context_start
            .checked_add((context.len() / channels) as u64)
            .ok_or(Error::PositionOverflow)?;
        let stats = StreamStats {
            input_end,
            output_end: first_output,
            max_buffer_frames: lead + context.len() / channels,
            ..StreamStats::default()
        };
        Ok(Self {
            bank,
            origin,
            history,
            stats,
            finished: false,
        })
    }

    /// Counters so far.
    pub fn stats(&self) -> StreamStats {
        self.stats
    }

    /// The coefficients in use.
    pub fn bank(&self) -> &PhaseBank {
        &self.bank
    }

    /// Number of interleaved channels.
    pub fn channels(&self) -> usize {
        self.history.len()
    }

    /// Takes input and returns every output frame that no longer depends on later input.
    pub fn push(&mut self, samples: &[f64]) -> Result<Vec<f64>, Error> {
        let mut out = Vec::new();
        self.push_into(samples, &mut out, None)?;
        Ok(out)
    }

    /// Ends the segment, treating later input as silence, and returns the rest.
    ///
    /// `end` is the total number of output frames, for example from
    /// [`SegmentPlan::output_frames`](crate::SegmentPlan::output_frames). `None` ends at
    /// the first output frame at or after the end of the input.
    pub fn finish(&mut self, end: Option<u64>) -> Result<Vec<f64>, Error> {
        let mut out = Vec::new();
        self.finish_into(end, &mut out, None)?;
        Ok(out)
    }

    /// [`Stream::push`] that appends to `out` and returns the number of frames added.
    ///
    /// Reusing `out` avoids allocation. When the flag is set, the call returns
    /// [`Error::Cancelled`] and the input counts as not received.
    pub fn push_into(
        &mut self,
        samples: &[f64],
        out: &mut Vec<f64>,
        cancel: Option<&AtomicBool>,
    ) -> Result<u64, Error> {
        self.push_checked(samples, out, || check_cancel(cancel))
    }

    /// [`Stream::finish`] that appends to `out` and returns the number of frames added.
    pub fn finish_into(
        &mut self,
        end: Option<u64>,
        out: &mut Vec<f64>,
        cancel: Option<&AtomicBool>,
    ) -> Result<u64, Error> {
        self.finish_checked(end, out, || check_cancel(cancel))
    }

    fn push_checked(
        &mut self,
        samples: &[f64],
        out: &mut Vec<f64>,
        check: impl FnMut() -> Result<(), Error>,
    ) -> Result<u64, Error> {
        if self.finished {
            return Err(Error::Finished);
        }
        let received = self
            .stats
            .input_end
            .checked_add(count_frames(samples, self.channels())?)
            .ok_or(Error::PositionOverflow)?;
        let ready = if self.bank.kind() == TableKind::Identity {
            received
        } else {
            let known = i128::from(received) - self.bank.future() as i128 - 2;
            self.bank.grid.frames_floor(known)?
        };
        let stop = ready.max(self.stats.output_end);
        let held = self.held();
        append(&mut self.history, samples)?;
        self.produce(received, stop, held, out, check)
    }

    fn finish_checked(
        &mut self,
        end: Option<u64>,
        out: &mut Vec<f64>,
        check: impl FnMut() -> Result<(), Error>,
    ) -> Result<u64, Error> {
        if self.finished {
            return Err(Error::Finished);
        }
        let received = self.stats.input_end;
        let stop = match end {
            Some(n) => n,
            None => self.bank.grid.frames_ceil(i128::from(received))?,
        };
        if stop < self.stats.output_end
            || (self.bank.kind() == TableKind::Identity && stop != received)
        {
            return Err(Error::InvalidEnd);
        }
        let held = self.held();
        if stop > self.stats.output_end {
            let right = self.bank.required_input(stop - 1).end;
            let silence = usize::try_from((right - i128::from(received)).max(0))
                .map_err(|_| Error::Capacity)?;
            for x in &mut self.history {
                x.try_reserve(silence).map_err(|_| Error::Capacity)?;
            }
            for x in &mut self.history {
                x.resize(held + silence, 0.0);
            }
        }
        let frames = self.produce(received, stop, held, out, check)?;
        self.history.iter_mut().for_each(Vec::clear);
        self.finished = true;
        Ok(frames)
    }

    /// Frames in `history`.
    fn held(&self) -> usize {
        self.history[0].len()
    }

    /// Renders up to `stop` and commits, or restores `history` (to `held`) and `out`.
    fn produce(
        &mut self,
        received: u64,
        stop: u64,
        held: usize,
        out: &mut Vec<f64>,
        check: impl FnMut() -> Result<(), Error>,
    ) -> Result<u64, Error> {
        let begin = out.len();
        if let Err(e) = self.render(stop, out, check) {
            self.history.iter_mut().for_each(|x| x.truncate(held));
            out.truncate(begin);
            return Err(e);
        }
        let frames = stop - self.stats.output_end;
        self.stats.input_end = received;
        self.stats.output_end = stop;
        self.stats.returned_frames += frames;
        self.stats.max_buffer_frames = self.stats.max_buffer_frames.max(self.held());
        self.stats.sample_peak = out[begin..]
            .iter()
            .fold(self.stats.sample_peak, |peak, x| peak.max(x.abs()));
        self.discard_history();
        Ok(frames)
    }

    fn render(
        &self,
        stop: u64,
        out: &mut Vec<f64>,
        mut check: impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        check()?;
        let channels = self.channels();
        let first = self.stats.output_end;
        let begin = out.len();
        let frames = usize::try_from(stop - first).map_err(|_| Error::Capacity)?;
        let added = frames.checked_mul(channels).ok_or(Error::Capacity)?;
        out.try_reserve(added).map_err(|_| Error::Capacity)?;
        out.resize(begin + added, 0.0);
        let out = &mut out[begin..];
        if self.bank.kind() == TableKind::Identity {
            let at = i128::from(first) - self.origin;
            for c in 0..channels {
                let x = self.input(c, at, frames)?;
                for (frame, &x) in out.chunks_exact_mut(channels).zip(x) {
                    frame[c] = x;
                }
            }
            return Ok(());
        }
        let mut m = first;
        for batch in out.chunks_mut(BATCH * channels) {
            if (m - first) % CANCEL_INTERVAL == 0 {
                check()?;
            }
            if self.bank.kind() == TableKind::Periodic && batch.len() == BATCH * channels {
                self.single_rows::<BATCH>(m, batch)?;
            } else {
                for (frame, m) in batch.chunks_exact_mut(channels).zip(m..) {
                    let s = self.bank.select(m);
                    match s.mix {
                        None => self.single_rows::<1>(m, frame)?,
                        Some(mix) => self.blended_rows(s.centre, s.row, mix, frame)?,
                    }
                }
            }
            m += BATCH as u64;
        }
        check()?;
        if out.iter().any(|x| !x.is_finite()) {
            return Err(Error::NonFiniteOutput);
        }
        Ok(())
    }

    /// `len` input samples of channel `c` from index `at` of the history.
    fn input(&self, c: usize, at: i128, len: usize) -> Result<&[f64], Error> {
        usize::try_from(at)
            .ok()
            .and_then(|at| self.history[c].get(at..at.checked_add(len)?))
            .ok_or(Error::MissingContext)
    }

    /// Input samples under a row whose centre is at input position `centre`.
    fn support(&self, c: usize, centre: i128) -> Result<&[f64], Error> {
        let at = centre - self.bank.past() as i128 - self.origin;
        self.input(c, at, self.bank.row_len())
    }

    /// Output frames `m..m + N`, one stored row each.
    fn single_rows<const N: usize>(&self, m: u64, out: &mut [f64]) -> Result<(), Error> {
        let channels = self.channels();
        let mut centres = [0; N];
        let mut rows: [&[f64]; N] = [&[]; N];
        for ((centre, row), m) in centres.iter_mut().zip(&mut rows).zip(m..) {
            let s = self.bank.select(m);
            *centre = s.centre;
            *row = self.bank.stored_row(s.row);
        }
        let mut c = 0;
        while c + 1 < channels {
            let mut x: [[&[f64]; 2]; N] = [[&[]; 2]; N];
            for (x, &centre) in x.iter_mut().zip(&centres) {
                *x = [self.support(c, centre)?, self.support(c + 1, centre)?];
            }
            let y = dot::products(rows, x);
            for (frame, y) in out.chunks_exact_mut(channels).zip(y) {
                frame[c..c + 2].copy_from_slice(&y);
            }
            c += 2;
        }
        if c < channels {
            let mut x: [[&[f64]; 1]; N] = [[&[]; 1]; N];
            for (x, &centre) in x.iter_mut().zip(&centres) {
                *x = [self.support(c, centre)?];
            }
            let y = dot::products(rows, x);
            for (frame, [y]) in out.chunks_exact_mut(channels).zip(y) {
                frame[c] = y;
            }
        }
        Ok(())
    }

    /// One output frame blended from six neighbouring rows.
    fn blended_rows(
        &self,
        centre: i128,
        row: usize,
        mix: [f64; 6],
        out: &mut [f64],
    ) -> Result<(), Error> {
        let rows: [&[f64]; 6] = std::array::from_fn(|j| self.bank.stored_row(row + j));
        for (c, out) in out.iter_mut().enumerate() {
            let y = dot::products(rows, [[self.support(c, centre)?]; 6]);
            // A weight of zero is skipped so that an overflow in an unused row stays unused.
            *out = mix
                .into_iter()
                .zip(y)
                .filter(|(a, _)| *a != 0.0)
                .fold(0.0, |sum, (a, [y])| sum + a * y);
        }
        Ok(())
    }

    fn discard_history(&mut self) {
        let guard = if self.bank.kind() == TableKind::Identity {
            0
        } else {
            HISTORY_GUARD
        };
        let needed = self.bank.required_input(self.stats.output_end).start - guard;
        let keep = needed.min(i128::from(self.stats.input_end));
        if keep > self.origin {
            let drop = (keep - self.origin) as usize;
            for x in &mut self.history {
                x.drain(..drop);
            }
            self.origin = keep;
        }
    }
}

fn check_channels(channels: usize) -> Result<(), Error> {
    if channels == 0 || channels > isize::MAX as usize / size_of::<f64>() {
        Err(Error::InvalidChannels)
    } else {
        Ok(())
    }
}

fn count_frames(x: &[f64], channels: usize) -> Result<u64, Error> {
    if x.len() % channels != 0 {
        return Err(Error::IncompleteFrame);
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(Error::NonFiniteSample);
    }
    Ok((x.len() / channels) as u64)
}

/// Appends interleaved samples to one vector per channel, or changes nothing.
fn append(history: &mut [Vec<f64>], samples: &[f64]) -> Result<(), Error> {
    let channels = history.len();
    for x in history.iter_mut() {
        x.try_reserve(samples.len() / channels)
            .map_err(|_| Error::Capacity)?;
    }
    for (c, x) in history.iter_mut().enumerate() {
        x.extend(samples.iter().skip(c).step_by(channels));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kernel, Prototype, Ratio};

    /// Interrupts after some frames have been rendered, without relying on timing.
    #[test]
    fn cancelling_while_rendering_restores_everything() {
        let taps: Vec<f64> = (0..=64)
            .map(|i| (f64::from(i) * std::f64::consts::PI / 64.0).sin().powi(2))
            .collect();
        let kernel = Kernel::new(&Prototype::new(&taps, None).unwrap()).unwrap();
        let bank = Arc::new(PhaseBank::new(&kernel, 44_100, 48_000, Ratio::ZERO).unwrap());
        let input: Vec<f64> = (0..8192).map(|i| f64::from(i % 37) * 1e-3).collect();
        let mut expected = Stream::new(Arc::clone(&bank), 2, &[]).unwrap();
        let mut actual = Stream::new(bank, 2, &[]).unwrap();
        for finish in [false, true] {
            let before = (actual.stats, actual.origin, actual.history.clone());
            let mut calls = 0;
            let check = || {
                calls += 1;
                if calls == 3 {
                    Err(Error::Cancelled)
                } else {
                    Ok(())
                }
            };
            let mut out = vec![0.5];
            let result = if finish {
                actual.finish_checked(None, &mut out, check)
            } else {
                actual.push_checked(&input, &mut out, check)
            };
            assert_eq!(result, Err(Error::Cancelled));
            assert_eq!(out, [0.5]);
            assert!(!actual.finished);
            assert_eq!(
                (actual.stats, actual.origin, actual.history.clone()),
                before
            );
            let (a, b) = if finish {
                (actual.finish(None).unwrap(), expected.finish(None).unwrap())
            } else {
                (actual.push(&input).unwrap(), expected.push(&input).unwrap())
            };
            assert!(a.len() > 2 * CANCEL_INTERVAL as usize);
            assert_eq!(a, b);
        }
    }
}
