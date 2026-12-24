use crate::Error;

/// Integer PCM produced by [`quantize`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quantized {
    /// Signed codes of the requested word length, right-aligned.
    pub codes: Vec<i32>,
    /// Number of samples that had to be clipped.
    pub clipped: usize,
}

/// Rounds to the nearest code (ties to even) and saturates. No dither is added.
///
/// Full scale is 1.0. If the output word is short enough to need dither, add it to
/// the samples before calling this.
pub fn quantize(samples: &[f64], bits: u8) -> Result<Quantized, Error> {
    if !(2..=32).contains(&bits) {
        return Err(Error::OutputBits);
    }
    if samples.iter().any(|x| !x.is_finite()) {
        return Err(Error::NonFiniteSample);
    }
    let scale = (1_u64 << (bits - 1)) as f64;
    let mut codes = Vec::new();
    codes
        .try_reserve_exact(samples.len())
        .map_err(|_| Error::Capacity)?;
    let mut clipped = 0;
    for &x in samples {
        let r = (x * scale).round_ties_even();
        clipped += usize::from(r < -scale || r >= scale);
        codes.push(r.clamp(-scale, scale - 1.0) as i32);
    }
    Ok(Quantized { codes, clipped })
}
