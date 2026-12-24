use std::{ops::Range, sync::atomic::AtomicBool};

use crate::{
    Error, Kernel, Ratio, check_cancel,
    grid::Grid,
    kernel::{RADIUS, lagrange6},
    valid_rate, zeroed,
};

/// Largest table with one row per phase, in coefficients.
const PERIODIC_LIMIT: u64 = 2_000_000;
const MAX_PERIODIC_ROWS: u32 = 4096;
/// Largest table of any kind, in coefficients.
const TABLE_LIMIT: u64 = 8_000_000;
/// Extra rows that let six-point interpolation reach past both ends of `[0, 1)`.
const EXTRA_ROWS: u64 = 5;
/// Spare input samples on each side of the kernel support.
const GUARD: u64 = 3;

/// How a [`PhaseBank`] stores its coefficients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    /// Equal rates and no start phase: samples pass through unchanged.
    Identity,
    /// One row for every phase that occurs.
    Periodic,
    /// Evenly spaced phases; six neighbouring rows are blended for each output frame.
    Interpolated,
}

/// The coefficients that produce one output frame.
#[derive(Debug, Clone)]
pub struct Row {
    /// Integer part of the output time, in input samples.
    pub centre: i128,
    /// Input position of `values[0]`.
    pub left: i128,
    /// Coefficients for consecutive input samples.
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Selection {
    pub centre: i128,
    /// First stored row to use.
    pub row: usize,
    /// Weights of six consecutive rows, or `None` to use a single row as it is.
    pub mix: Option<[f64; 6]>,
}

/// Coefficients for one rate pair and start phase.
///
/// A bank never changes after construction and can be shared by any number of
/// streams with the same rates and start phase.
#[derive(Debug)]
pub struct PhaseBank {
    input_rate: u32,
    output_rate: u32,
    start: Ratio,
    pub(crate) grid: Grid,
    kind: TableKind,
    past: usize,
    future: usize,
    phases: usize,
    width: usize,
    rows: Vec<f64>,
}

impl PhaseBank {
    /// Builds the table. `start` is the position of output frame 0 in input samples.
    pub fn new(
        kernel: &Kernel,
        input_rate: u32,
        output_rate: u32,
        start: Ratio,
    ) -> Result<Self, Error> {
        Self::build(kernel, input_rate, output_rate, start, None)
    }

    /// Same as [`PhaseBank::new`], but gives up with [`Error::Cancelled`] once the flag is set.
    pub fn build(
        kernel: &Kernel,
        input_rate: u32,
        output_rate: u32,
        start: Ratio,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, Error> {
        check_cancel(cancel)?;
        if !valid_rate(input_rate) || !valid_rate(output_rate) {
            return Err(Error::Rate);
        }
        let grid = Grid::new(input_rate, output_rate, start)?;
        let mut bank = Self {
            input_rate,
            output_rate,
            start,
            grid,
            kind: TableKind::Identity,
            past: 0,
            future: 0,
            phases: 1,
            width: 1,
            rows: Vec::new(),
        };
        if input_rate == output_rate && start == Ratio::ZERO {
            bank.rows.push(1.0);
            return Ok(bank);
        }
        // Prototype taps per input sample.
        let scale = 2.0 * f64::from(input_rate.min(output_rate)) / f64::from(input_rate);
        let before = ((kernel.taps() - 1 + RADIUS) as f64 - kernel.delay()) / scale;
        let after = (kernel.delay() + RADIUS as f64) / scale;
        let past = before.ceil().max(0.0) as u64 + GUARD;
        let future = after.ceil() as u64 + GUARD;
        let width = past + future + 1;
        let periodic = grid.q <= MAX_PERIODIC_ROWS && width * u64::from(grid.q) <= PERIODIC_LIMIT;
        let (kind, phases, stored) = if periodic {
            let q = u64::from(grid.q);
            (TableKind::Periodic, q, q)
        } else {
            let phases = (PERIODIC_LIMIT / width).clamp(16, 256);
            (TableKind::Interpolated, phases, phases + EXTRA_ROWS)
        };
        if width * phases > TABLE_LIMIT {
            return Err(Error::TableLimit);
        }
        bank.kind = kind;
        bank.past = past as usize;
        bank.future = future as usize;
        bank.phases = phases as usize;
        bank.width = width as usize;
        bank.rows = zeroed((stored * width) as usize)?;
        for (i, row) in bank.rows.chunks_exact_mut(width as usize).enumerate() {
            check_cancel(cancel)?;
            let phase = if periodic {
                grid.position(i as u64, true).1
            } else {
                (i as f64 - 2.0) / phases as f64
            };
            kernel.sample_row(row, phase, scale, past as usize, cancel)?;
        }
        Ok(bank)
    }

    /// Input sample rate in Hz.
    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    /// Output sample rate in Hz.
    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    /// Position of output frame 0, in input samples.
    pub fn start(&self) -> Ratio {
        self.start
    }

    /// How the coefficients are stored.
    pub fn kind(&self) -> TableKind {
        self.kind
    }

    /// Input samples used before the centre.
    pub fn past(&self) -> usize {
        self.past
    }

    /// Input samples used after the centre. This is the lookahead of a stream.
    pub fn future(&self) -> usize {
        self.future
    }

    /// Number of phases in `[0, 1)`.
    pub fn phases(&self) -> usize {
        self.phases
    }

    /// Coefficients per row.
    pub fn row_len(&self) -> usize {
        self.width
    }

    /// Number of stored coefficients.
    pub fn table_len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn select(&self, m: u64) -> Selection {
        let (centre, fraction) = self.grid.position(m, self.kind != TableKind::Interpolated);
        if self.kind == TableKind::Interpolated {
            let t = fraction * self.phases as f64;
            let row = (t as usize).min(self.phases - 1);
            Selection {
                centre,
                row,
                mix: Some(lagrange6(t - row as f64)),
            }
        } else {
            Selection {
                centre,
                row: (m % self.phases as u64) as usize,
                mix: None,
            }
        }
    }

    pub(crate) fn stored_row(&self, i: usize) -> &[f64] {
        &self.rows[i * self.width..(i + 1) * self.width]
    }

    /// Input positions that output frame `m` depends on. Negative ones lie before the segment.
    pub fn required_input(&self, m: u64) -> Range<i128> {
        let centre = self.grid.position(m, false).0;
        centre - self.past as i128..centre + self.future as i128 + 1
    }

    /// The coefficients applied for output frame `m`.
    pub fn row(&self, m: u64) -> Result<Row, Error> {
        let s = self.select(m);
        let mut values = zeroed(self.width)?;
        match s.mix {
            None => values.copy_from_slice(self.stored_row(s.row)),
            Some(mix) => {
                for (j, a) in mix.into_iter().enumerate() {
                    for (v, &w) in values.iter_mut().zip(self.stored_row(s.row + j)) {
                        *v += a * w;
                    }
                }
            }
        }
        Ok(Row {
            centre: s.centre,
            left: s.centre - self.past as i128,
            values,
        })
    }
}
