//! The vector operations of the network, chosen when the crate is built.

use adapter::memory;

/// Half of the first layer: what one side contributes to the output.
pub const HALF: usize = 512;
pub const WIDTH: usize = 2 * HALF;
pub const SECOND: usize = 32;
/// Groups of four neighbouring outputs of the first layer.
pub const GROUPS: usize = WIDTH / 4;

/// 16-bit sums of one side.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub struct Sums(pub [i16; WIDTH]);

#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub struct SmallWeights(pub [i8; WIDTH]);

/// Sums that go to the result directly, one for each set of output layers.
#[derive(Clone, Copy)]
#[repr(C, align(32))]
pub struct Totals(pub [i32; 8]);

/// `from + added - removed`, with rows named by their place in a table.
#[inline(always)]
pub fn tally<const ROWS: usize>(
    from: Totals,
    table: &[Totals; ROWS],
    added: &[u32],
    removed: &[u32],
) -> Totals {
    let mut to = from;
    for &row in added {
        for (total, value) in to.0.iter_mut().zip(table[row as usize].0) {
            *total = total.wrapping_add(value);
        }
    }
    for &row in removed {
        for (total, value) in to.0.iter_mut().zip(table[row as usize].0) {
            *total = total.wrapping_sub(value);
        }
    }
    to
}

/// Activated outputs of the first layer.
#[repr(C, align(64))]
pub struct Active(pub [u8; WIDTH]);

pub use kernels::{activate, multiply_groups, nonzero_groups};

/// Inputs of the third layer in groups of four.
pub const THIRD_GROUPS: usize = 2 * SECOND / 4;

use lanes::*;

/// `to = from + added - removed`, block by block with the sums in registers.
#[inline(always)]
fn combine_rows<R, const ROWS: usize>(
    from: &Sums,
    to: &mut Sums,
    table: &[R; ROWS],
    added: &[u32],
    removed: &[u32],
    lanes: impl Fn(&R, usize) -> I16s,
) {
    const BLOCK: usize = LANES * REGISTERS;
    const { assert!(WIDTH.is_multiple_of(BLOCK)) };
    for start in (0..WIDTH).step_by(BLOCK) {
        let mut sums: [I16s; REGISTERS] =
            std::array::from_fn(|register| load(lanes_at(&from.0, start + register * LANES)));
        for &row in added {
            let row = &table[row as usize];
            for (register, sum) in sums.iter_mut().enumerate() {
                *sum = add(*sum, lanes(row, start + register * LANES));
            }
        }
        for &row in removed {
            let row = &table[row as usize];
            for (register, sum) in sums.iter_mut().enumerate() {
                *sum = sub(*sum, lanes(row, start + register * LANES));
            }
        }
        for (register, sum) in sums.into_iter().enumerate() {
            store(&mut to.0[start..].as_chunks_mut().0[register], sum);
        }
    }
}

#[inline]
pub fn combine<const ROWS: usize>(
    from: &Sums,
    to: &mut Sums,
    table: &[Sums; ROWS],
    added: &[u32],
    removed: &[u32],
) {
    combine_rows(from, to, table, added, removed, |row, at| {
        load(lanes_at(&row.0, at))
    });
}

/// The same for 8-bit weights.
#[inline]
pub fn combine_small<const ROWS: usize>(
    from: &Sums,
    to: &mut Sums,
    table: &[SmallWeights; ROWS],
    added: &[u32],
    removed: &[u32],
) {
    combine_rows(from, to, table, added, removed, |row, at| {
        widen(lanes_at(&row.0, at))
    });
}

#[inline(always)]
fn lanes_at<T>(values: &[T; WIDTH], start: usize) -> &[T; LANES] {
    assert!(start + LANES <= WIDTH);
    // SAFETY: just checked; an array has the alignment of its elements.
    unsafe { &*values.as_ptr().add(start).cast() }
}

/// Asks for the start of a row ahead of its use. The CPU notices by itself that
/// the rest follows.
#[inline(always)]
pub fn prefetch(row: &SmallWeights) {
    memory::prefetch(row.0.as_ptr());
}

#[cfg(target_feature = "avx512bw")]
mod lanes {
    use std::arch::x86_64::*;

    pub const LANES: usize = 32;
    pub const REGISTERS: usize = 16;
    pub type I16s = __m512i;

    // SAFETY (all): the build requires AVX-512BW, and the arrays are as long as
    // the vector that is read or written.
    #[inline(always)]
    pub fn load(from: &[i16; LANES]) -> I16s {
        unsafe { _mm512_loadu_si512(from.as_ptr().cast()) }
    }

    #[inline(always)]
    pub fn widen(from: &[i8; LANES]) -> I16s {
        unsafe { _mm512_cvtepi8_epi16(_mm256_loadu_si256(from.as_ptr().cast())) }
    }

    #[inline(always)]
    pub fn store(to: &mut [i16; LANES], value: I16s) {
        unsafe { _mm512_storeu_si512(to.as_mut_ptr().cast(), value) }
    }

    #[inline(always)]
    pub fn add(a: I16s, b: I16s) -> I16s {
        unsafe { _mm512_add_epi16(a, b) }
    }

    #[inline(always)]
    pub fn sub(a: I16s, b: I16s) -> I16s {
        unsafe { _mm512_sub_epi16(a, b) }
    }
}

#[cfg(all(target_feature = "avx2", not(target_feature = "avx512bw")))]
mod lanes {
    use std::arch::x86_64::*;

    pub const LANES: usize = 16;
    pub const REGISTERS: usize = 8;
    pub type I16s = __m256i;

    // SAFETY (all): the build requires AVX2, and the arrays are as long as the
    // vector that is read or written.
    #[inline(always)]
    pub fn load(from: &[i16; LANES]) -> I16s {
        unsafe { _mm256_loadu_si256(from.as_ptr().cast()) }
    }

    #[inline(always)]
    pub fn widen(from: &[i8; LANES]) -> I16s {
        unsafe { _mm256_cvtepi8_epi16(_mm_loadu_si128(from.as_ptr().cast())) }
    }

    #[inline(always)]
    pub fn store(to: &mut [i16; LANES], value: I16s) {
        unsafe { _mm256_storeu_si256(to.as_mut_ptr().cast(), value) }
    }

    #[inline(always)]
    pub fn add(a: I16s, b: I16s) -> I16s {
        unsafe { _mm256_add_epi16(a, b) }
    }

    #[inline(always)]
    pub fn sub(a: I16s, b: I16s) -> I16s {
        unsafe { _mm256_sub_epi16(a, b) }
    }
}

#[cfg(target_feature = "neon")]
mod lanes {
    use std::arch::aarch64::*;

    pub const LANES: usize = 8;
    pub const REGISTERS: usize = 16;
    pub type I16s = int16x8_t;

    // SAFETY (all): the build requires NEON, and the arrays are as long as the
    // vector that is read or written.
    #[inline(always)]
    pub fn load(from: &[i16; LANES]) -> I16s {
        unsafe { vld1q_s16(from.as_ptr()) }
    }

    #[inline(always)]
    pub fn widen(from: &[i8; LANES]) -> I16s {
        unsafe { vmovl_s8(vld1_s8(from.as_ptr())) }
    }

    #[inline(always)]
    pub fn store(to: &mut [i16; LANES], value: I16s) {
        unsafe { vst1q_s16(to.as_mut_ptr(), value) }
    }

    #[inline(always)]
    pub fn add(a: I16s, b: I16s) -> I16s {
        unsafe { vaddq_s16(a, b) }
    }

    #[inline(always)]
    pub fn sub(a: I16s, b: I16s) -> I16s {
        unsafe { vsubq_s16(a, b) }
    }
}

/// Plain arrays, which the compiler turns into whatever vectors the CPU has.
#[cfg(not(any(target_feature = "avx2", target_feature = "neon")))]
mod lanes {
    pub const LANES: usize = 8;
    pub const REGISTERS: usize = 8;
    pub type I16s = [i16; LANES];

    #[inline(always)]
    pub fn load(from: &[i16; LANES]) -> I16s {
        *from
    }

    #[inline(always)]
    pub fn widen(from: &[i8; LANES]) -> I16s {
        from.map(i16::from)
    }

    #[inline(always)]
    pub fn store(to: &mut [i16; LANES], value: I16s) {
        *to = value;
    }

    #[inline(always)]
    pub fn add(a: I16s, b: I16s) -> I16s {
        std::array::from_fn(|lane| a[lane].wrapping_add(b[lane]))
    }

    #[inline(always)]
    pub fn sub(a: I16s, b: I16s) -> I16s {
        std::array::from_fn(|lane| a[lane].wrapping_sub(b[lane]))
    }
}

/// Positions of the set bits of every byte.
#[cfg(any(
    target_feature = "neon",
    all(target_feature = "avx2", not(target_feature = "avx512bw"))
))]
static BITS: [[u16; 8]; 256] = {
    let mut table = [[0; 8]; 256];
    let mut byte = 0;
    while byte < 256 {
        let (mut bit, mut count) = (0, 0);
        while bit < 8 {
            if byte >> bit & 1 == 1 {
                table[byte][count] = bit;
                count += 1;
            }
            bit += 1;
        }
        byte += 1;
    }
    table
};

/// Everything the output layers need, as its definition.
#[cfg(any(test, not(any(target_feature = "avx2", target_feature = "neon"))))]
pub mod plain {
    use super::*;

    /// Clips the sum of both kinds of input to 0..=255 and multiplies the two
    /// halves of the side with each other.
    pub fn activate(squares: &Sums, relations: &Sums, output: &mut [u8; HALF]) {
        let clipped = |index: usize| {
            let sum = squares.0[index].wrapping_add(relations.0[index]);
            u32::from(sum.clamp(0, 255) as u16)
        };
        for (index, output) in output.iter_mut().enumerate() {
            *output = ((clipped(index) * clipped(index + HALF)) >> 9) as u8;
        }
    }

    /// Lists the groups that are not all zero.
    pub fn nonzero_groups(active: &Active, output: &mut [u16; GROUPS]) -> usize {
        let mut count = 0;
        for (index, group) in active.0.as_chunks::<4>().0.iter().enumerate() {
            output[count] = index as u16;
            count += usize::from(*group != [0; 4]);
            if count == GROUPS {
                break;
            }
        }
        count
    }

    /// Matrix product over the listed groups only.
    pub fn multiply_groups<const COUNT: usize>(
        input: &[u8],
        groups: &[u16],
        weights: &[[i8; 4 * SECOND]; COUNT],
    ) -> [i32; SECOND] {
        let values: &[[u8; 4]; COUNT] = input
            .as_chunks()
            .0
            .try_into()
            .expect("four values for every group");
        let mut sums = [0; SECOND];
        for &group in groups {
            let group = usize::from(group) % COUNT;
            let input = &values[group];
            for (sum, weights) in sums.iter_mut().zip(weights[group].as_chunks::<4>().0) {
                for (&value, &weight) in input.iter().zip(weights) {
                    *sum += i32::from(value) * i32::from(weight);
                }
            }
        }
        sums
    }
}

#[cfg(not(any(target_feature = "avx2", target_feature = "neon")))]
use plain as kernels;

#[cfg(target_feature = "avx512bw")]
mod kernels {
    use super::*;
    use std::arch::x86_64::*;

    #[inline]
    pub fn activate(squares: &Sums, relations: &Sums, output: &mut [u8; HALF]) {
        // SAFETY: the build requires AVX-512BW and all vectors come from arrays.
        unsafe {
            let (zero, top) = (_mm512_setzero_si512(), _mm512_set1_epi16(255));
            let clipped = |start| {
                let sum = add(
                    load(lanes_at(&squares.0, start)),
                    load(lanes_at(&relations.0, start)),
                );
                _mm512_min_epi16(_mm512_max_epi16(sum, zero), top)
            };
            for (block, output) in output.as_chunks_mut::<LANES>().0.iter_mut().enumerate() {
                let start = block * LANES;
                let product = _mm512_mullo_epi16(clipped(start), clipped(start + HALF));
                let bytes = _mm512_cvtepi16_epi8(_mm512_srli_epi16::<9>(product));
                _mm256_storeu_si256(output.as_mut_ptr().cast(), bytes);
            }
        }
    }

    #[inline]
    pub fn nonzero_groups(active: &Active, output: &mut [u16; GROUPS]) -> usize {
        const NUMBERS: [u16; GROUPS] = {
            let mut numbers = [0; GROUPS];
            let mut index = 0;
            while index < GROUPS {
                numbers[index] = index as u16;
                index += 1;
            }
            numbers
        };
        let mut count = 0;
        for (block, bytes) in active.0.as_chunks::<64>().0.iter().enumerate() {
            // SAFETY: as above; every block adds at most 16 numbers, so the 16
            // written ones fit in the output.
            unsafe {
                let groups = _mm512_loadu_si512(bytes.as_ptr().cast());
                let mask = _mm512_test_epi32_mask(groups, groups);
                let numbers = _mm256_loadu_si256(NUMBERS.as_ptr().add(16 * block).cast());
                let packed = compress(mask, numbers);
                debug_assert!(count + 16 <= GROUPS);
                _mm256_storeu_si256(output.as_mut_ptr().add(count).cast(), packed);
                count += mask.count_ones() as usize;
            }
        }
        count
    }

    #[inline(always)]
    fn compress(mask: u16, numbers: __m256i) -> __m256i {
        // SAFETY: AVX-512F, or VBMI2 where the build has it.
        unsafe {
            #[cfg(all(target_feature = "avx512vbmi2", target_feature = "avx512vl"))]
            return _mm256_maskz_compress_epi16(mask, numbers);
            #[cfg(not(all(target_feature = "avx512vbmi2", target_feature = "avx512vl")))]
            return _mm512_cvtepi32_epi16(_mm512_maskz_compress_epi32(
                mask,
                _mm512_cvtepu16_epi32(numbers),
            ));
        }
    }

    #[inline]
    pub fn multiply_groups<const COUNT: usize>(
        input: &[u8],
        groups: &[u16],
        weights: &[[i8; 4 * SECOND]; COUNT],
    ) -> [i32; SECOND] {
        let values: &[[u8; 4]; COUNT] = input
            .as_chunks()
            .0
            .try_into()
            .expect("four values for every group");
        // SAFETY: as above; group numbers are reduced to their range.
        unsafe {
            let mut even = [_mm512_setzero_si512(); 2];
            let mut odd = even;
            let product = |sums: &mut [__m512i; 2], group: u16| {
                let group = usize::from(group) % COUNT;
                let input = i32::from_ne_bytes(values[group]);
                let input = _mm512_set1_epi32(input);
                for (sum, weights) in sums.iter_mut().zip(weights[group].as_chunks::<64>().0) {
                    *sum = dot(*sum, input, _mm512_loadu_si512(weights.as_ptr().cast()));
                }
            };
            let (pairs, rest) = groups.as_chunks::<2>();
            for pair in pairs {
                product(&mut even, pair[0]);
                product(&mut odd, pair[1]);
            }
            for &group in rest {
                product(&mut even, group);
            }
            let mut sums = [0; SECOND];
            for (half, output) in sums.as_chunks_mut::<16>().0.iter_mut().enumerate() {
                let sum = _mm512_add_epi32(even[half], odd[half]);
                _mm512_storeu_si512(output.as_mut_ptr().cast(), sum);
            }
            sums
        }
    }

    #[inline(always)]
    fn dot(sum: __m512i, values: __m512i, weights: __m512i) -> __m512i {
        // SAFETY: as above. Values are at most 127, so pairs fit 16 bits.
        unsafe {
            #[cfg(target_feature = "avx512vnni")]
            return _mm512_dpbusd_epi32(sum, values, weights);
            #[cfg(not(target_feature = "avx512vnni"))]
            return _mm512_add_epi32(
                sum,
                _mm512_madd_epi16(_mm512_maddubs_epi16(values, weights), _mm512_set1_epi16(1)),
            );
        }
    }
}

#[cfg(all(target_feature = "avx2", not(target_feature = "avx512bw")))]
mod kernels {
    use super::*;
    use std::arch::x86_64::*;

    #[inline]
    pub fn activate(squares: &Sums, relations: &Sums, output: &mut [u8; HALF]) {
        // SAFETY: the build requires AVX2 and all vectors come from arrays.
        unsafe {
            let (zero, top) = (_mm256_setzero_si256(), _mm256_set1_epi16(255));
            let clipped = |start| {
                let sum = add(
                    load(lanes_at(&squares.0, start)),
                    load(lanes_at(&relations.0, start)),
                );
                _mm256_min_epi16(_mm256_max_epi16(sum, zero), top)
            };
            let product = |start| {
                let product = _mm256_mullo_epi16(clipped(start), clipped(start + HALF));
                _mm256_srli_epi16::<9>(product)
            };
            for (block, output) in output.as_chunks_mut::<32>().0.iter_mut().enumerate() {
                let start = block * 2 * LANES;
                let bytes = _mm256_packus_epi16(product(start), product(start + LANES));
                let ordered = _mm256_permute4x64_epi64::<0b11_01_10_00>(bytes);
                _mm256_storeu_si256(output.as_mut_ptr().cast(), ordered);
            }
        }
    }

    #[inline]
    pub fn nonzero_groups(active: &Active, output: &mut [u16; GROUPS]) -> usize {
        let mut count = 0;
        for (block, bytes) in active.0.as_chunks::<32>().0.iter().enumerate() {
            // SAFETY: as above; every block adds at most 8 numbers, so the 8
            // written ones fit in the output.
            unsafe {
                let groups = _mm256_loadu_si256(bytes.as_ptr().cast());
                let empty = _mm256_cmpeq_epi32(groups, _mm256_setzero_si256());
                let mask = !_mm256_movemask_ps(_mm256_castsi256_ps(empty)) as u8;
                let bits = _mm_loadu_si128(BITS[usize::from(mask)].as_ptr().cast());
                let numbers = _mm_add_epi16(bits, _mm_set1_epi16(8 * block as i16));
                debug_assert!(count + 8 <= GROUPS);
                _mm_storeu_si128(output.as_mut_ptr().add(count).cast(), numbers);
                count += mask.count_ones() as usize;
            }
        }
        count
    }

    #[inline]
    pub fn multiply_groups<const COUNT: usize>(
        input: &[u8],
        groups: &[u16],
        weights: &[[i8; 4 * SECOND]; COUNT],
    ) -> [i32; SECOND] {
        let values: &[[u8; 4]; COUNT] = input
            .as_chunks()
            .0
            .try_into()
            .expect("four values for every group");
        // SAFETY: as above; group numbers are reduced to their range. Values are
        // at most 127, so sums of two products fit 16 bits.
        unsafe {
            let ones = _mm256_set1_epi16(1);
            let mut parts = [_mm256_setzero_si256(); SECOND / 8];
            for &group in groups {
                let group = usize::from(group) % COUNT;
                let input = i32::from_ne_bytes(values[group]);
                let input = _mm256_set1_epi32(input);
                for (sum, weights) in parts.iter_mut().zip(weights[group].as_chunks::<32>().0) {
                    let weights = _mm256_loadu_si256(weights.as_ptr().cast());
                    let products = _mm256_madd_epi16(_mm256_maddubs_epi16(input, weights), ones);
                    *sum = _mm256_add_epi32(*sum, products);
                }
            }
            let mut sums = [0; SECOND];
            for (sum, output) in parts.into_iter().zip(sums.as_chunks_mut::<8>().0) {
                _mm256_storeu_si256(output.as_mut_ptr().cast(), sum);
            }
            sums
        }
    }
}

#[cfg(target_feature = "neon")]
mod kernels {
    use super::*;
    use std::arch::aarch64::*;

    #[inline]
    pub fn activate(squares: &Sums, relations: &Sums, output: &mut [u8; HALF]) {
        // SAFETY: the build requires NEON and all vectors come from arrays.
        unsafe {
            // Sixteen sums, clipped to 0..=255 as they get narrower.
            let clipped = |start| {
                let sum = |start| {
                    add(
                        load(lanes_at(&squares.0, start)),
                        load(lanes_at(&relations.0, start)),
                    )
                };
                vqmovun_high_s16(vqmovun_s16(sum(start)), sum(start + LANES))
            };
            for (block, output) in output.as_chunks_mut::<16>().0.iter_mut().enumerate() {
                let start = block * 2 * LANES;
                let (a, b) = (clipped(start), clipped(start + HALF));
                let low = vmull_u8(vget_low_u8(a), vget_low_u8(b));
                let high = vmull_high_u8(a, b);
                // The upper bytes are the products shifted by eight; one is left.
                let upper = vuzp2q_u8(vreinterpretq_u8_u16(low), vreinterpretq_u8_u16(high));
                vst1q_u8(output.as_mut_ptr(), vshrq_n_u8::<1>(upper));
            }
        }
    }

    #[inline]
    pub fn nonzero_groups(active: &Active, output: &mut [u16; GROUPS]) -> usize {
        const PLACES: [u16; 8] = [1, 2, 4, 8, 16, 32, 64, 128];
        let mut count = 0;
        for (block, bytes) in active.0.as_chunks::<32>().0.iter().enumerate() {
            // SAFETY: as above; every block adds at most 8 numbers, so the 8
            // written ones fit in the output.
            unsafe {
                let filled = |at: usize| {
                    let groups = vreinterpretq_u32_u8(vld1q_u8(bytes.as_ptr().add(at)));
                    vreinterpretq_u16_u32(vtstq_u32(groups, groups))
                };
                let filled = vuzp1q_u16(filled(0), filled(16));
                let mask = vaddvq_u16(vandq_u16(filled, vld1q_u16(PLACES.as_ptr())));
                let bits = vld1q_u16(BITS[usize::from(mask as u8)].as_ptr());
                let numbers = vaddq_u16(bits, vdupq_n_u16(8 * block as u16));
                debug_assert!(count + 8 <= GROUPS);
                vst1q_u16(output.as_mut_ptr().add(count), numbers);
                count += mask.count_ones() as usize;
            }
        }
        count
    }

    /// Vectors that hold one row of weights.
    const PARTS: usize = SECOND / 4;
    /// Sums kept side by side, so that no product waits for the one before it.
    const SETS: usize = 16 / PARTS;

    #[inline]
    pub fn multiply_groups<const COUNT: usize>(
        input: &[u8],
        groups: &[u16],
        weights: &[[i8; 4 * SECOND]; COUNT],
    ) -> [i32; SECOND] {
        let values: &[[u8; 4]; COUNT] = input
            .as_chunks()
            .0
            .try_into()
            .expect("four values for every group");
        // SAFETY: as above; group numbers are reduced to their range.
        unsafe {
            let mut sets = [[vdupq_n_s32(0); PARTS]; SETS];
            for groups in groups.chunks(SETS) {
                for (sums, &group) in sets.iter_mut().zip(groups) {
                    let group = usize::from(group) % COUNT;
                    let input = i32::from_ne_bytes(values[group]);
                    let input = vreinterpretq_s8_s32(vdupq_n_s32(input));
                    for (sum, weights) in sums.iter_mut().zip(weights[group].as_chunks::<16>().0) {
                        *sum = dot(*sum, input, vld1q_s8(weights.as_ptr()));
                    }
                }
            }
            let mut total = [0; SECOND];
            for (part, output) in total.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let sum = sets
                    .iter()
                    .fold(vdupq_n_s32(0), |sum, set| vaddq_s32(sum, set[part]));
                vst1q_s32(output.as_mut_ptr(), sum);
            }
            total
        }
    }

    /// Adds the products of each group of four. Values are at most 127, so they are the same
    /// with a sign, and two products fit 16 bits.
    #[inline(always)]
    fn dot(sum: int32x4_t, values: int8x16_t, weights: int8x16_t) -> int32x4_t {
        // SAFETY: the build requires NEON, and the instruction only where the build has it.
        unsafe {
            #[cfg(target_feature = "dotprod")]
            {
                let mut sum = sum;
                std::arch::asm!(
                    "sdot {sum:v}.4s, {values:v}.16b, {weights:v}.16b",
                    sum = inout(vreg) sum,
                    values = in(vreg) values,
                    weights = in(vreg) weights,
                    options(pure, nomem, nostack, preserves_flags),
                );
                sum
            }
            #[cfg(not(target_feature = "dotprod"))]
            {
                let low = vmull_s8(vget_low_s8(values), vget_low_s8(weights));
                let high = vmull_high_s8(values, weights);
                vpadalq_s16(sum, vpaddq_s16(low, high))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_kernels_match_the_definition() {
        let mut state = 5u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..50 {
            let spread = [40, 300, 2_000][round % 3];
            let mut sums = || {
                Sums(std::array::from_fn(|_| {
                    (random() % (2 * spread)) as i16 - spread as i16
                }))
            };
            let (squares, relations) = (sums(), sums());
            let mut fast = Active([0; WIDTH]);
            let mut slow = Active([0; WIDTH]);
            for half in 0..2 {
                activate(&squares, &relations, &mut fast.0.as_chunks_mut().0[half]);
                plain::activate(&squares, &relations, &mut slow.0.as_chunks_mut().0[half]);
            }
            assert_eq!(fast.0, slow.0);

            let (mut listed, mut expected) = ([0; GROUPS], [0; GROUPS]);
            let count = nonzero_groups(&fast, &mut listed);
            assert_eq!(count, plain::nonzero_groups(&slow, &mut expected));
            assert_eq!(listed[..count], expected[..count]);

            let mut weights = Box::new([[0i8; 4 * SECOND]; GROUPS]);
            weights.as_flattened_mut().fill_with(|| random() as i8);
            assert_eq!(
                multiply_groups(&fast.0, &listed[..count], &weights),
                plain::multiply_groups(&slow.0, &expected[..count], &weights)
            );
        }
    }
}
