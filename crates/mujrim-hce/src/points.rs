//! Two sums in one number: what counts in the middlegame and in the endgame.

/// The endgame is in the upper half. The halves can be added and subtracted
/// together as long as each stays within 16 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct Points(i32);

impl Points {
    pub const ZERO: Self = Self(0);

    pub const fn new(middle: i16, end: i16) -> Self {
        Self(((end as i32) << 16).wrapping_add(middle as i32))
    }

    pub const fn middle(self) -> i32 {
        self.0 as i16 as i32
    }

    pub const fn end(self) -> i32 {
        // A negative lower half has borrowed from the upper one.
        (self.0.wrapping_add(0x8000) >> 16) as i16 as i32
    }

    #[inline]
    pub const fn plus(self, other: Self) -> Self {
        Self(self.0.wrapping_add(other.0))
    }

    #[inline]
    pub const fn minus(self, other: Self) -> Self {
        Self(self.0.wrapping_sub(other.0))
    }

    #[inline]
    pub const fn times(self, count: i32) -> Self {
        Self(self.0.wrapping_mul(count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_do_not_disturb_each_other() {
        for (middle, end) in [(0, 0), (5, -7), (-5, 7), (-300, -400), (i16::MIN, i16::MAX)] {
            let points = Points::new(middle, end);
            assert_eq!(points.middle(), i32::from(middle));
            assert_eq!(points.end(), i32::from(end));
        }
        let sum = Points::new(-3, 9).times(-40).minus(Points::new(1, -1));
        assert_eq!((sum.middle(), sum.end()), (119, -359));
        assert_eq!(sum.plus(Points::ZERO), sum);
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn sums_are_sums_of_their_halves() {
        let [a, b, c, d]: [i16; 4] = kani::any();
        let (Some(middle), Some(end)) = (a.checked_add(c), b.checked_add(d)) else {
            return;
        };
        let sum = Points::new(a, b).plus(Points::new(c, d));
        assert!(sum.middle() == i32::from(middle) && sum.end() == i32::from(end));
        assert!(sum.minus(Points::new(c, d)) == Points::new(a, b));
    }

    #[kani::proof]
    fn a_product_is_the_product_of_both_halves() {
        let (middle, end, count): (i16, i16, i8) = kani::any();
        let product = |half: i16| i32::from(half) * i32::from(count);
        let fits = |value: i32| i16::try_from(value).is_ok();
        kani::assume(fits(product(middle)) && fits(product(end)));
        let points = Points::new(middle, end).times(i32::from(count));
        assert!(points.middle() == product(middle) && points.end() == product(end));
    }
}
