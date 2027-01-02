//! The few vector operations the network needs, chosen when the crate is built.

pub use lanes::*;

#[cfg(target_feature = "avx512bw")]
mod lanes {
    use std::arch::x86_64::*;

    pub const LANES: usize = 32;
    pub type I16s = __m512i;
    pub type I32s = __m512i;

    // SAFETY (whole module): this build requires AVX-512BW, the pointers come
    // from arrays of LANES numbers, and unaligned access is allowed.
    macro_rules! vector {
        ($($name:ident($($arg:ident: $kind:ty),*) -> $out:ty = $body:expr;)*) => {
            $(#[inline(always)]
            pub fn $name($($arg: $kind),*) -> $out {
                unsafe { $body }
            })*
        };
    }

    vector! {
        load(from: &[i16; LANES]) -> I16s = _mm512_loadu_si512(from.as_ptr().cast());
        store(to: &mut [i16; LANES], value: I16s) -> () = _mm512_storeu_si512(to.as_mut_ptr().cast(), value);
        add(a: I16s, b: I16s) -> I16s = _mm512_add_epi16(a, b);
        sub(a: I16s, b: I16s) -> I16s = _mm512_sub_epi16(a, b);
        clamp(a: I16s, top: i16) -> I16s =
            _mm512_min_epi16(_mm512_max_epi16(a, _mm512_setzero_si512()), _mm512_set1_epi16(top));
        multiply_low(a: I16s, b: I16s) -> I16s = _mm512_mullo_epi16(a, b);
        multiply_pairs(a: I16s, b: I16s) -> I32s = _mm512_madd_epi16(a, b);
        zero() -> I32s = _mm512_setzero_si512();
        add_wide(a: I32s, b: I32s) -> I32s = _mm512_add_epi32(a, b);
        total(a: I32s) -> i32 = _mm512_reduce_add_epi32(a);
    }
}

#[cfg(all(target_feature = "avx2", not(target_feature = "avx512bw")))]
mod lanes {
    use std::arch::x86_64::*;

    pub const LANES: usize = 16;
    pub type I16s = __m256i;
    pub type I32s = __m256i;

    // SAFETY (whole module): this build requires AVX2, the pointers come from
    // arrays of LANES numbers, and unaligned access is allowed.
    macro_rules! vector {
        ($($name:ident($($arg:ident: $kind:ty),*) -> $out:ty = $body:expr;)*) => {
            $(#[inline(always)]
            pub fn $name($($arg: $kind),*) -> $out {
                unsafe { $body }
            })*
        };
    }

    vector! {
        load(from: &[i16; LANES]) -> I16s = _mm256_loadu_si256(from.as_ptr().cast());
        store(to: &mut [i16; LANES], value: I16s) -> () = _mm256_storeu_si256(to.as_mut_ptr().cast(), value);
        add(a: I16s, b: I16s) -> I16s = _mm256_add_epi16(a, b);
        sub(a: I16s, b: I16s) -> I16s = _mm256_sub_epi16(a, b);
        clamp(a: I16s, top: i16) -> I16s =
            _mm256_min_epi16(_mm256_max_epi16(a, _mm256_setzero_si256()), _mm256_set1_epi16(top));
        multiply_low(a: I16s, b: I16s) -> I16s = _mm256_mullo_epi16(a, b);
        multiply_pairs(a: I16s, b: I16s) -> I32s = _mm256_madd_epi16(a, b);
        zero() -> I32s = _mm256_setzero_si256();
        add_wide(a: I32s, b: I32s) -> I32s = _mm256_add_epi32(a, b);
        total(a: I32s) -> i32 = {
            let half = _mm_add_epi32(_mm256_castsi256_si128(a), _mm256_extracti128_si256::<1>(a));
            let pair = _mm_add_epi32(half, _mm_srli_si128::<8>(half));
            _mm_cvtsi128_si32(_mm_add_epi32(pair, _mm_srli_si128::<4>(pair)))
        };
    }
}

#[cfg(target_feature = "neon")]
mod lanes {
    use std::arch::aarch64::*;

    pub const LANES: usize = 8;
    pub type I16s = int16x8_t;
    pub type I32s = int32x4_t;

    // SAFETY (whole module): this build requires NEON, and the pointers come from
    // arrays of LANES numbers.
    macro_rules! vector {
        ($($name:ident($($arg:ident: $kind:ty),*) -> $out:ty = $body:expr;)*) => {
            $(#[inline(always)]
            pub fn $name($($arg: $kind),*) -> $out {
                unsafe { $body }
            })*
        };
    }

    vector! {
        load(from: &[i16; LANES]) -> I16s = vld1q_s16(from.as_ptr());
        store(to: &mut [i16; LANES], value: I16s) -> () = vst1q_s16(to.as_mut_ptr(), value);
        add(a: I16s, b: I16s) -> I16s = vaddq_s16(a, b);
        sub(a: I16s, b: I16s) -> I16s = vsubq_s16(a, b);
        clamp(a: I16s, top: i16) -> I16s =
            vminq_s16(vmaxq_s16(a, vdupq_n_s16(0)), vdupq_n_s16(top));
        multiply_low(a: I16s, b: I16s) -> I16s = vmulq_s16(a, b);
        multiply_pairs(a: I16s, b: I16s) -> I32s = vpaddq_s32(
            vmull_s16(vget_low_s16(a), vget_low_s16(b)),
            vmull_high_s16(a, b),
        );
        zero() -> I32s = vdupq_n_s32(0);
        add_wide(a: I32s, b: I32s) -> I32s = vaddq_s32(a, b);
        total(a: I32s) -> i32 = vaddvq_s32(a);
    }
}

/// Plain arrays, which the compiler turns into whatever vectors the CPU has.
#[cfg(not(any(target_feature = "avx2", target_feature = "neon")))]
mod lanes {
    pub const LANES: usize = 8;
    pub type I16s = [i16; LANES];
    pub type I32s = [i32; LANES / 2];

    #[inline(always)]
    pub fn load(from: &[i16; LANES]) -> I16s {
        *from
    }

    #[inline(always)]
    pub fn store(to: &mut [i16; LANES], value: I16s) {
        *to = value;
    }

    #[inline(always)]
    fn each(a: I16s, b: I16s, operation: impl Fn(i16, i16) -> i16) -> I16s {
        std::array::from_fn(|lane| operation(a[lane], b[lane]))
    }

    #[inline(always)]
    pub fn add(a: I16s, b: I16s) -> I16s {
        each(a, b, i16::wrapping_add)
    }

    #[inline(always)]
    pub fn sub(a: I16s, b: I16s) -> I16s {
        each(a, b, i16::wrapping_sub)
    }

    #[inline(always)]
    pub fn clamp(a: I16s, top: i16) -> I16s {
        a.map(|value| value.clamp(0, top))
    }

    #[inline(always)]
    pub fn multiply_low(a: I16s, b: I16s) -> I16s {
        each(a, b, i16::wrapping_mul)
    }

    #[inline(always)]
    pub fn multiply_pairs(a: I16s, b: I16s) -> I32s {
        let product = |lane: usize| i32::from(a[lane]) * i32::from(b[lane]);
        std::array::from_fn(|pair| product(2 * pair) + product(2 * pair + 1))
    }

    #[inline(always)]
    pub fn zero() -> I32s {
        [0; LANES / 2]
    }

    #[inline(always)]
    pub fn add_wide(a: I32s, b: I32s) -> I32s {
        std::array::from_fn(|lane| a[lane].wrapping_add(b[lane]))
    }

    #[inline(always)]
    pub fn total(a: I32s) -> i32 {
        a.into_iter().fold(0, i32::wrapping_add)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_matches_its_definition() {
        let numbers = |seed: i32| -> [i16; LANES] {
            std::array::from_fn(|lane| (seed * (lane as i32 * 7_919 + 104_729)) as i16)
        };
        for seed in 1..200 {
            let (a, b) = (numbers(seed), numbers(-3 * seed));
            let (x, y) = (load(&a), load(&b));
            let check = |value, expected: &dyn Fn(i16, i16) -> i16| {
                let mut found = [0; LANES];
                store(&mut found, value);
                let all = a.iter().zip(&b).map(|(&a, &b)| expected(a, b));
                assert!(all.eq(found), "{a:?} {b:?} {found:?}");
            };
            check(add(x, y), &|a, b| a.wrapping_add(b));
            check(sub(x, y), &|a, b| a.wrapping_sub(b));
            check(clamp(x, 255), &|a, _| a.clamp(0, 255));
            check(multiply_low(x, y), &|a, b| a.wrapping_mul(b));
            let products = a.iter().zip(&b).map(|(&a, &b)| i32::from(a) * i32::from(b));
            let sum = products.fold(0, i32::wrapping_add);
            assert_eq!(total(add_wide(zero(), multiply_pairs(x, y))), sum);
        }
    }
}
