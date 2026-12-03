//! Mergeable binary64 moments. Each finite sample is an integer multiple of
//! 2^-1074. Accumulate its first and second moments on those exact lattices;
//! normalize only when emitting the final fractions.
use super::*;

const SCALE: usize = 1074;
const CHUNK: usize = 256;

// A finite scaled binary64 sample needs at most 2098 bits; multiplying
// and accumulating adds at most twice the host-sized count width. Track a
// fixed scratch admission for the retained chunk and total plus final ratio
// arithmetic, rather than allocating state proportional to sample length.
const SCRATCH_BYTES: usize = 8192;

#[derive(Default)]
struct Moments {
    count: usize,
    sum: BigInt,
    squares: BigInt,
}

impl Moments {
    fn push(&mut self, value: f64) -> NumericResult<()> {
        if !value.is_finite() {
            return Err("nonfinite real value");
        }
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as usize;
        let mut mantissa = bits & ((1_u64 << 52) - 1);
        if exponent != 0 {
            mantissa |= 1_u64 << 52;
        }
        self.count += 1;
        if mantissa != 0 {
            // In these units, normals shift the implicit significand
            // by E-1; subnormals already use the lattice's base scale.
            let shift = exponent.saturating_sub(1);
            let sample = BigInt::from(mantissa) << shift;
            if bits >> 63 == 0 {
                self.sum += sample;
            } else {
                self.sum -= sample;
            }
            let mantissa = u128::from(mantissa);
            self.squares += BigInt::from(mantissa * mantissa) << (2 * shift);
        }
        Ok(())
    }

    fn merge(&mut self, other: Self) {
        self.count += other.count;
        self.sum += other.sum;
        self.squares += other.squares;
    }

    fn exact_ratios(self) -> (Q, Q) {
        debug_assert!(self.count > 0);
        let n = BigInt::from(self.count);
        let centered = &n * self.squares - &self.sum * &self.sum;
        debug_assert!(!centered.is_negative());
        (
            Q::new(self.sum, &n << SCALE),
            Q::new(centered, (&n * &n) << (2 * SCALE)),
        )
    }
}

pub(super) fn collect(xs: Series<'_>, call: &Call<'_, '_>) -> R<(Q, Q, MemoryReservation)> {
    debug_assert!(!xs.is_empty());
    let scratch = call.number(resources::reserve(SCRATCH_BYTES))?;
    let poll = crate::hir_eval::cancellation::Periodic::new();
    let mut total = Moments::default();
    let mut partial = Moments::default();
    for (i, value) in xs.iter().enumerate() {
        call.number(poll.step())?;
        let V::Real(value) = value.as_ref() else {
            return Err(crate::hir_eval::invariant(
                call.span,
                "checked real statistics contain a non-real sample",
            ));
        };
        call.number(partial.push(*value))?;
        if (i + 1) % CHUNK == 0 {
            total.merge(std::mem::take(&mut partial));
        }
    }
    total.merge(partial);
    let (mean, variance) = total.exact_ratios();
    Ok((mean, variance, scratch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dyadic_merges_match_independent_exact_ratios_across_finite_scales() {
        let samples = [
            0.0,
            -0.0,
            f64::from_bits(1),
            -f64::from_bits(1),
            f64::MIN_POSITIVE,
            0.1,
            -1e200,
            1e200,
            f64::MAX,
            -f64::MAX,
            1e-300,
        ];
        let xs = samples.map(|x| wide::from_real(x).unwrap());
        let n = q(xs.len());
        let mean = xs.iter().cloned().sum::<Q>() / &n;
        let variance = xs.iter().map(|x| (x - &mean).pow(2)).sum::<Q>() / n;
        for width in [1, 2, 3, 8, samples.len()] {
            let mut aggregate = Moments::default();
            for segment in samples.chunks(width) {
                let mut part = Moments::default();
                for sample in segment {
                    part.push(*sample).unwrap();
                }
                aggregate.merge(part);
            }
            assert_eq!(aggregate.exact_ratios(), (mean.clone(), variance.clone()));
        }
        assert!(Moments::default().push(f64::INFINITY).is_err());
    }
}
