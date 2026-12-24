//! Inner products.
//!
//! The order of additions is part of the numeric result: four running sums, taps
//! taken in turn, added as `(0 + 1) + (2 + 3)`. The AVX2 path keeps that order and
//! does not fuse multiplications with additions, so the output does not depend on
//! the CPU. Its speed comes from computing several products side by side.
//!
//! The AVX2 path is the only unsafe code in the crate.

/// `out += scale * x`
pub(crate) fn add_scaled(out: &mut [f64], x: &[f64], scale: f64) {
    for (o, &v) in out.iter_mut().zip(x) {
        *o += v * scale;
    }
}

/// Applies each of `N` rows to its own inputs from `C` channels.
///
/// All rows and inputs must have the same length.
pub(crate) fn products<const N: usize, const C: usize>(
    rows: [&[f64]; N],
    inputs: [[&[f64]; C]; N],
) -> [[f64; C]; N] {
    let taps = rows.first().map_or(0, |row| row.len());
    assert!(rows.iter().all(|row| row.len() == taps));
    assert!(inputs.as_flattened().iter().all(|x| x.len() == taps));
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        let whole = taps / 4 * 4;
        // SAFETY: the CPU supports AVX2 and every slice holds at least `whole` values.
        #[allow(unsafe_code)]
        let sums = unsafe { avx2::running_sums(rows, inputs, whole) };
        return std::array::from_fn(|j| {
            std::array::from_fn(|c| total(sums[j][c], &rows[j][whole..], &inputs[j][c][whole..]))
        });
    }
    std::array::from_fn(|j| std::array::from_fn(|c| portable(rows[j], inputs[j][c])))
}

/// Adds the last `len % 4` taps and combines the running sums.
fn total(mut sums: [f64; 4], row: &[f64], x: &[f64]) -> f64 {
    for (s, (k, v)) in sums.iter_mut().zip(row.iter().zip(x)) {
        *s += v * k;
    }
    (sums[0] + sums[1]) + (sums[2] + sums[3])
}

fn portable(row: &[f64], x: &[f64]) -> f64 {
    let (rows, xs) = (row.chunks_exact(4), x.chunks_exact(4));
    let (row, x) = (rows.remainder(), xs.remainder());
    let mut sums = [0.0; 4];
    for (k, v) in rows.zip(xs) {
        for i in 0..4 {
            sums[i] += v[i] * k[i];
        }
    }
    total(sums, row, x)
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use std::arch::x86_64::{
        _mm256_add_pd, _mm256_loadu_pd, _mm256_mul_pd, _mm256_setzero_pd, _mm256_storeu_pd,
    };

    /// # Safety
    ///
    /// The CPU must support AVX2. `whole` must be a multiple of 4, and every row and
    /// input must hold at least `whole` values.
    #[allow(unsafe_code)]
    #[target_feature(enable = "avx2")]
    pub unsafe fn running_sums<const N: usize, const C: usize>(
        rows: [&[f64]; N],
        inputs: [[&[f64]; C]; N],
        whole: usize,
    ) -> [[[f64; 4]; C]; N] {
        let rows = rows.map(<[f64]>::as_ptr);
        let inputs = inputs.map(|channels| channels.map(<[f64]>::as_ptr));
        let mut out = [[[0.0; 4]; C]; N];
        // SAFETY: `t + 4 <= whole`, so every read stays inside its slice. Each store
        // writes one array of four values.
        unsafe {
            let mut sums = [[_mm256_setzero_pd(); C]; N];
            for t in (0..whole).step_by(4) {
                for j in 0..N {
                    let k = _mm256_loadu_pd(rows[j].add(t));
                    for c in 0..C {
                        let x = _mm256_loadu_pd(inputs[j][c].add(t));
                        sums[j][c] = _mm256_add_pd(sums[j][c], _mm256_mul_pd(x, k));
                    }
                }
            }
            for (out, sums) in out.iter_mut().zip(sums) {
                for (out, sum) in out.iter_mut().zip(sums) {
                    _mm256_storeu_pd(out.as_mut_ptr(), sum);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(row: &[f64], x: &[f64]) -> f64 {
        let mut s = [0.0; 4];
        for (i, (k, v)) in row.iter().zip(x).enumerate() {
            s[i % 4] += v * k;
        }
        (s[0] + s[1]) + (s[2] + s[3])
    }

    /// Every remainder of the row length, on this CPU and on the baseline path.
    #[test]
    fn all_paths_agree_to_the_last_bit() {
        let mut state = 1_u32;
        let mut noise = |n: usize| -> Vec<f64> {
            (0..n)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    f64::from(state as i32) / 2_147_483_648.0
                })
                .collect()
        };
        for taps in (0..20).chain([257, 1022]) {
            let rows: Vec<_> = (0..6).map(|_| noise(taps)).collect();
            let inputs: Vec<_> = (0..12).map(|_| noise(taps)).collect();
            let r: [&[f64]; 6] = std::array::from_fn(|j| &rows[j][..]);
            let x: [[&[f64]; 2]; 6] =
                std::array::from_fn(|j| std::array::from_fn(|c| &inputs[2 * j + c][..]));
            let bits = |y: [[f64; 2]; 6]| y.map(|y| y.map(f64::to_bits));
            let expected: [[f64; 2]; 6] =
                std::array::from_fn(|j| std::array::from_fn(|c| plain(r[j], x[j][c])));
            assert_eq!(bits(products(r, x)), bits(expected), "{taps} taps");
            let baseline =
                std::array::from_fn(|j| std::array::from_fn(|c| portable(r[j], x[j][c])));
            assert_eq!(bits(baseline), bits(expected), "{taps} taps");
        }
    }
}
