# Design notes

Notes on the trade-offs behind [Vernier SRC](../README.md) and the ideas we tried and left out.

## Single prototype grid

Designing a separate filter for every rate pair means either embedding a filter-design solver inside the resampler or shipping a table per pair. Placing the prototype on a grid of twice the lower sample rate avoids both: the lower Nyquist frequency always lands at 0.25 cycles per sample on that grid, so one set of taps works across rate pairs.

Because output sample times rarely align with prototype taps, `Kernel` has to evaluate the prototype between taps. The 256× Kaiser-windowed sinc table and six-point Lagrange read are finer than the 180 dB example prototype needs: redesigning that prototype for 220 dB drops the passband errors in [results/accuracy.md](../results/accuracy.md) from roughly −186 dB to −222 dB.

Each phase row is normalized to sum to 1 so that a DC or steady input does not ripple slightly from one output frame to the next.

## Full phase tables vs. interpolated rows

When every phase is stored (`TableKind::Periodic`), an output frame costs a single dot product. Interpolating across six stored phases (`TableKind::Interpolated`) costs roughly six times as much, so `PhaseBank` precomputes the full periodic table whenever it has at most 4096 rows and fits within 2,000,000 coefficients (16 MB).

The interpolated table exists as a fallback for ratios with few common factors; storing every phase of 44,099 → 48,001 Hz directly would require 48,001 rows.

## Bit-identical output and error recovery

- Output positions are derived from integer frame indices rather than stepped forward with floating-point increments, which would accumulate rounding error and make the output depend on where a stream started.
- Dot products sum into four accumulators in a fixed order and combine them at the end. The AVX2 path preserves that exact tree.
- Multiply and add are kept separate even on CPUs with FMA, so machines with and without FMA produce identical bits.

Stream calls are atomic on error: if `push` or `finish` fails, the stream state and previously emitted output are left untouched, so the caller can retry with corrected data.

## Clock and track boundaries

- **Tracks at the output rate are copied rather than resampled.** Their true start time usually falls between two output frames, and preserving that sub-frame offset would mean filtering audio that is already at the target rate. Snapping to the nearest frame shifts the track by at most half a frame, while later tracks are still placed from the exact accumulated rational time.
- **A converted segment's end frame depends on what follows it.** `begin_conversion` and `finish_conversion` are split so playback of a track can start before the sample rate of the next track is known.
- **Whole frames and the fractional remainder are stored separately.** That keeps the denominator bounded by the least common multiple of the rates encountered, rather than growing with playback duration.

## What was left out

- **Hiding the sub-frame snap before a copied track.** You could absorb that gap by shifting the preceding converted track or nudging its ratio near the end, but either approach alters resampled audio just to hide less than half a frame of offset.
- **Extrapolating across a rate change.** At a rate boundary, the resampler pads past the track end with zeros. We experimented with predicting what the adjacent track would look like at the current rate, which assumes a continuous waveform across the cut that the samples themselves do not guarantee. When you do have real look-back samples at the same rate, you can pass them to `Stream::new`.
- **Signal-adaptive filters.** We tried adapting the filter around transients to cut pre-ringing, but as soon as the input itself carried a noise floor like that of 24-bit audio, almost none of the reduction was left.
- **Dither.** Dither belongs at the final quantization stage, where the target word length is known, rather than inside the resampler.
