# Vernier SRC

[日本語](README.ja.md)

PCM sample rate conversion in Rust, using only the standard library.

- One prototype FIR lowpass covers any pair of integer rates up to 768 kHz, aside from extreme downsampling ratios (see [Limitations](#limitations)).
- When tracks at different sample rates play back to back, `SnapClock` assigns output frames to tracks in exact rational time, so frames are never dropped or duplicated and timing error does not build up.
- Output is bit-identical regardless of how the input is split into blocks.

No filter presets are bundled; you pass in your own lowpass taps.

## Use

Add this to `Cargo.toml` (Rust 1.85 or later):

```toml
[dependencies]
vernier-src = { git = "https://github.com/yohakucraft/vernier-src", tag = "v0.1.0" }
```

```rust
use std::sync::Arc;
use vernier_src::{Error, Kernel, PhaseBank, Prototype, Ratio, Stream, quantize};

fn main() -> Result<(), Error> {
    // Placeholder 3-tap lowpass; in real use, pass a filter designed at 2 * min(f_in, f_out).
    let prototype = Prototype::new(&[0.25, 0.5, 0.25], None)?;
    let kernel = Kernel::new(&prototype)?;
    let bank = Arc::new(PhaseBank::new(&kernel, 44_100, 48_000, Ratio::ZERO)?);

    let mut stream = Stream::new(bank, 2, &[])?;
    let input = vec![0.1; 2 * 4410]; // interleaved stereo
    let mut output = stream.push(&input)?; // feed one block at a time
    output.extend(stream.finish(None)?);
    assert_eq!(output.len(), 2 * 4800);

    let pcm = quantize(&output, 24)?;
    assert_eq!(pcm.clipped, 0);
    Ok(())
}
```

The `join_wavs` example uses a small Kaiser-windowed sinc builder in [examples/support/mod.rs](examples/support/mod.rs) to concatenate WAV files of different sample rates into a single 48 kHz file:

```sh
cargo run --release --example join_wavs -- 48000 output.wav first.wav second.wav
```

## How it works

### One prototype for every rate pair

The prototype lowpass is designed at twice the lower of the two sample rates. On that grid, the lower Nyquist frequency always sits at 0.25 cycles per sample, so one set of taps works for any rate pair.

Evaluating an arbitrary output time requires reading between taps. `Kernel` oversamples the prototype 256× with a Kaiser-windowed sinc (30 taps to each side, β = 25) and reads between table points using six-point Lagrange interpolation to form a continuous kernel $H$.

For input rate $F_i$, output rate $F_o$, and filter delay $d$ (in prototype taps), an output frame at fractional input position $t$ weights input sample $j$ by:

$$c_j = H\big((t - j)k + d\big), \qquad k = \frac{2\min(F_i, F_o)}{F_i}$$

Each phase row is normalized to sum to 1.

### Coefficient tables

When $F_i / F_o$ reduces to $p / q$, only $q$ distinct phases occur. If $q \le 4096$ and the table fits within 2,000,000 coefficients, `PhaseBank` precomputes every phase (`TableKind::Periodic`). With the 481-tap example filter, every pair of standard rates from 44.1 to 768 kHz takes this path; 44.1 → 48 kHz needs $q = 160$ rows.

For awkward or coprime pairs such as 44,099 → 48,001 Hz, `PhaseBank` stores up to 256 evenly spaced phases and interpolates across six neighboring rows per output frame (`TableKind::Interpolated`).

Each output frame's input position is computed directly from its integer frame index rather than accumulated step by step, so block boundaries have no effect on the output bits.

### Gapless clock

Suppose tracks at 44.1, 48, and 96 kHz play back to back into a 48 kHz output. Track boundaries generally land between two output frames. `SnapClock` resolves them with three rules:

- A track already at the output rate snaps to the nearest output frame and copies its samples unchanged.
- Any other track is resampled starting at the next unassigned output frame, passing the sub-frame offset from the true boundary into `PhaseBank` as an initial phase so the audio stays aligned in time.
- Consecutive tracks at the same rate are merged into one resampled span.

| Track | Input frames | Output frames | Shift | Start phase |
|---|---:|---:|---:|---:|
| 44.1 kHz | 1000 | 0 to 1087 | 0 | 0 |
| 48 kHz | 1500 | 1088 to 2587 | −64/147 frame | 0 |
| 96 kHz | 999 | 2588 to 3086 | 0 | −128/147 sample |
| 44.1 kHz | 1001 | 3087 to 4177 | 0 | −55/64 sample |

The 48 kHz track shifts by less than half an output frame, and that snap offset does not carry over to later tracks.

The crate is named after the vernier scale, which reads fractional positions by lining up two scales of different pitch. Further design notes and trade-offs are in [docs/design.md](docs/design.md).

## Accuracy

`cargo bench --bench accuracy` resamples a 15-tone signal spanning up to 0.9 of the lower Nyquist frequency and compares the output against the same tones synthesized directly at the target rate, using the 481-tap example filter (180 dB target). For downsampling pairs, it also runs 50 single tones between the two Nyquist frequencies and reports the worst remaining alias.

| Input | Output | Table | Passband error | Worst rejected tone |
|---:|---:|---|---:|---:|
| 44,100 | 48,000 | Periodic | −186.1 dB | |
| 48,000 | 44,100 | Periodic | −186.4 dB | −179.0 dB |
| 44,100 | 96,000 | Periodic | −186.1 dB | |
| 96,000 | 44,100 | Periodic | −186.5 dB | −186.3 dB |
| 192,000 | 48,000 | Periodic | −186.5 dB | −193.2 dB |
| 44,099 | 48,001 | Interpolated | −186.1 dB | |
| 48,001 | 44,099 | Interpolated | −186.4 dB | −179.0 dB |

Errors are RMS relative to the input level. They reflect how closely the resampler follows the supplied prototype filter; a different prototype will give different numbers.

`cargo bench --bench sweep` runs the same check one frequency at a time:

![Error of one converted tone by frequency, for three rate pairs](figures/error-by-frequency.svg)

Error stays near or below −180 dB everywhere outside 0.9–1.0 of the lower Nyquist frequency, where the example filter rolls off.

`cargo bench --bench speed` measures throughput on your machine. On x86-64, AVX2 is used automatically when available and produces the exact same bits as the scalar code.

### Reproduce

```sh
cargo bench --bench accuracy > results/accuracy.md
cargo bench --bench sweep > results/sweep.csv
cargo bench --bench limits > results/limits.md
python scripts/plot.py   # draws figures/error-by-frequency.svg, standard library only
```

The files in [results](results) were generated with Rust 1.95.0 on Windows 11 (x86-64). The last digits may vary slightly on other platforms whose standard-library trig functions round differently.

## Limitations

- Internal processing uses `f64` samples. `quantize` rounds to integer PCM without dither; add dither beforehand if you need it.
- Extreme downsampling ratios can exceed the coefficient table budget and return `Error::TableLimit`. With the 481-tap example filter, every pair of integer rates down to a ratio of about 1/1,800 succeeds; steeper drops work only when the reduced ratio keeps the phase count small, such as 768,000 → 375 Hz (2048:1, a single phase). [results/limits.md](results/limits.md) lists the tested limits for three input rates.
- Sample rates are fixed per stream; asynchronous or drifting clock ratios are not supported.
- Chaining a long sequence of mutually coprime sample rates can eventually overflow the 128-bit denominator in `SnapClock`, which returns `ClockError::Overflow` rather than rounding.

## Background

Vernier SRC was developed alongside a desktop audio player that is still in progress. The measurements in [ffmpeg-soxr-precision](https://github.com/yohakucraft/ffmpeg-soxr-precision) grew out of the same work.

Yohaku Craft ([@yohakucraft](https://x.com/yohakucraft)) set the scope, decided what to test and publish, and takes responsibility for this repository. AI tools (Claude, ChatGPT, and Gemini) were used for research, implementation, tests, and drafting.

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option. This covers the code, text, figures and data alike.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
