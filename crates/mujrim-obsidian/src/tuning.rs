//! Every search constant with its range. They are plain constants, except in a
//! build with the `tune` feature, where each thread can play with other values.

macro_rules! constants {
    ($($name:ident = $value:literal in $min:literal..$max:literal;)*) => {
        #[expect(non_camel_case_types)]
        #[cfg(feature = "tune")]
        enum Index { $($name),* }

        $(
            #[cfg(not(feature = "tune"))]
            #[inline(always)]
            pub const fn $name() -> i32 {
                $value
            }

            #[cfg(feature = "tune")]
            #[inline(always)]
            pub fn $name() -> i32 {
                VALUES.with(|values| values[Index::$name as usize].get())
            }
        )*

        #[cfg(feature = "tune")]
        pub const ALL: &[tuner::Parameter] = &[
            $(tuner::Parameter { name: stringify!($name), default: $value, min: $min, max: $max }),*
        ];

        #[cfg(feature = "tune")]
        thread_local! {
            static VALUES: [std::cell::Cell<i32>; ALL.len()] =
                const { [$(std::cell::Cell::new($value)),*] };
        }

        #[cfg(test)]
        #[test]
        fn defaults_are_inside_their_ranges() {
            $(assert!(($min..=$max).contains(&$value), stringify!($name));)*
        }
    };
}

/// Uses other values on this thread from now on.
#[cfg(feature = "tune")]
pub fn set(values: &[i32]) {
    VALUES.with(|known| {
        known
            .iter()
            .zip(values)
            .for_each(|(known, &value)| known.set(value))
    });
}

constants! {
    // Reductions, in 1024ths of a ply.
    reduction_base = 835 in 200..1600;
    reduction_slope = 440 in 250..700;
    reduction_noisy = 588 in 300..1024;
    reduction_cut = 1472 in 400..2600;
    reduction_improving = 164 in 0..900;
    reduction_worsening = 244 in 0..1200;
    reduction_gain = 400 in 0..1024;
    reduction_line = 1044 in 0..2000;
    reduction_on_line = 694 in 0..1500;
    reduction_check = 913 in 0..2000;
    reduction_known_capture = 486 in 0..1600;
    reduction_cutoffs = 762 in 0..2000;
    reduction_quiet_merit = 11777 in 5000..24000;
    reduction_noisy_merit = 13649 in 5000..30000;
    reduction_correction = 523 in 0..1600;

    // Pruning before any move is tried.
    table_margin = 441 in 150..800;
    hopeless_base = 296 in 80..600;
    hopeless_depth = 223 in 80..500;
    ahead_depth = 63 in 30..140;
    ahead_improving = 75 in 0..160;
    ahead_correction = 18 in 0..80;
    ahead_share = 600 in 0..1024;
    pass_base = 4288 in 2500..6500;
    pass_depth = 351 in 150..600;
    pass_lead = 185 in 90..400;
    pass_margin = 143 in 0..320;
    pass_margin_depth = 16 in 0..45;
    capture_margin = 229 in 80..360;
    capture_improving = 50 in 0..140;

    // Skipping moves.
    enough_base = 5 in 1..10;
    enough_depth = 1144 in 500..2000;
    futile_base = 89 in 20..260;
    futile_depth = 101 in 40..200;
    futile_merit = 121 in 60..500;
    bad_merit = 6184 in 1500..9000;
    quiet_loss = 18 in 8..50;
    noisy_loss = 81 in 30..180;
    noisy_loss_merit = 82 in 30..250;

    // Extensions.
    single_margin = 988 in 400..2400;
    single_line = 896 in 0..2400;
    double_margin = 17 in 0..80;
    triple_margin = 113 in 30..260;

    // Re-searches and windows.
    deeper_base = 46 in 10..120;
    window = 24 in 6..40;
    previous_reduction_gain = 141 in 40..360;

    // Following captures.
    follow_margin = 143 in 40..320;

    // Learning.
    reward_depth = 240 in 60..360;
    reward_base = 18 in 0..300;
    reward_most = 2061 in 700..3800;
    penalty_depth = 177 in 60..400;
    penalty_base = 32 in 0..300;
    penalty_most = 1659 in 600..3600;
    refuted_share = 811 in 100..1600;
    refuted_alone = 400 in 0..1600;
    swing_share = 715 in 0..1800;
    swing_most = 813 in 200..2400;
    learn_fade = 256 in 0..900;

    // Move ordering.
    order_quiet = 407 in 100..1000;
    order_pawns = 238 in 0..700;
    order_last = 249 in 60..600;
    order_own = 261 in 60..600;
    order_fourth = 153 in 0..500;
    order_sixth = 117 in 0..500;
    order_root = 992 in 0..4000;
    order_escape = 27 in 0..50;
    order_check = 4000 in 0..12000;
    order_lure = 3500 in 0..12000;
    order_noisy = 253 in 60..700;

    // Using the clock, in thousandths.
    time_share = 34 in 15..70;
    time_increment = 750 in 400..1000;
    time_ceiling = 320 in 100..600;
    time_effort = 1620 in 1200..2400;
    time_effort_share = 1250 in 600..2200;
    time_unsettled = 1240 in 900..2000;
    time_settled = 50 in 0..100;
    time_drop = 909 in 0..2500;
    time_drop_most = 1500 in 1000..2600;
    time_falling = 0 in 0..1500;

    // Correcting the evaluation.
    correct_pawns = 38 in 8..90;
    correct_pieces = 44 in 8..90;
    correct_steps = 32 in 0..90;
    correct_far = 25 in 0..90;
    correct_rate = 133 in 40..320;
    material_base = 694 in 500..1000;
    material_share = 36 in 0..100;
    fade = 239 in 140..400;
}
