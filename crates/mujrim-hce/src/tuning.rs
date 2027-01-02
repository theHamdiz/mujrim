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
    reduction_base = 831 in 200..1600;
    reduction_slope = 494 in 250..700;
    reduction_noisy = 613 in 300..1024;
    reduction_cut = 1451 in 400..2600;
    reduction_improving = 169 in 0..900;
    reduction_worsening = 200 in 0..1200;
    reduction_gain = 334 in 0..1024;
    reduction_line = 1071 in 0..2000;
    reduction_on_line = 703 in 0..1500;
    reduction_check = 936 in 0..2000;
    reduction_known_capture = 491 in 0..1600;
    reduction_cutoffs = 726 in 0..2000;
    reduction_quiet_merit = 10517 in 5000..24000;
    reduction_noisy_merit = 13292 in 5000..30000;
    reduction_correction = 498 in 0..1600;

    // Pruning before any move is tried.
    table_margin = 427 in 150..800;
    hopeless_base = 313 in 80..600;
    hopeless_depth = 212 in 80..500;
    ahead_depth = 74 in 30..140;
    ahead_improving = 65 in 0..160;
    ahead_correction = 19 in 0..80;
    ahead_share = 623 in 0..1024;
    pass_base = 4299 in 2500..6500;
    pass_depth = 349 in 150..600;
    pass_lead = 185 in 90..400;
    pass_margin = 164 in 0..320;
    pass_margin_depth = 15 in 0..45;
    capture_margin = 234 in 80..360;
    capture_improving = 46 in 0..140;

    // Skipping moves.
    enough_base = 4 in 1..10;
    enough_depth = 1043 in 500..2000;
    futile_base = 58 in 20..260;
    futile_depth = 83 in 40..200;
    futile_merit = 60 in 60..500;
    bad_merit = 6151 in 1500..9000;
    quiet_loss = 17 in 8..50;
    noisy_loss = 74 in 30..180;
    noisy_loss_merit = 81 in 30..250;

    // Extensions.
    single_margin = 962 in 400..2400;
    single_line = 1091 in 0..2400;
    double_margin = 19 in 0..80;
    triple_margin = 116 in 30..260;

    // Re-searches and windows.
    deeper_base = 45 in 10..120;
    window = 23 in 6..40;
    previous_reduction_gain = 141 in 40..360;

    // Following captures.
    follow_margin = 145 in 40..320;

    // Learning.
    reward_depth = 224 in 60..360;
    reward_base = 34 in 0..300;
    reward_most = 1971 in 700..3800;
    penalty_depth = 221 in 60..400;
    penalty_base = 10 in 0..300;
    penalty_most = 1660 in 600..3600;
    refuted_share = 767 in 100..1600;
    refuted_alone = 423 in 0..1600;
    swing_share = 765 in 0..1800;
    swing_most = 856 in 200..2400;
    learn_fade = 197 in 0..900;

    // Move ordering.
    order_quiet = 347 in 100..1000;
    order_pawns = 257 in 0..700;
    order_last = 259 in 60..600;
    order_own = 249 in 60..600;
    order_fourth = 161 in 0..500;
    order_sixth = 103 in 0..500;
    order_root = 823 in 0..4000;
    order_escape = 24 in 0..50;
    order_check = 4385 in 0..12000;
    order_lure = 3531 in 0..12000;
    order_noisy = 256 in 60..700;

    // Using the clock, in thousandths.
    time_share = 34 in 15..70;
    time_increment = 744 in 400..1000;
    time_ceiling = 304 in 100..600;
    time_effort = 1624 in 1200..2400;
    time_effort_share = 1274 in 600..2200;
    time_unsettled = 1234 in 900..2000;
    time_settled = 51 in 0..100;
    time_drop = 820 in 0..2500;
    time_drop_most = 1467 in 1000..2600;
    time_falling = 14 in 0..1500;

    // Correcting the evaluation.
    correct_pawns = 38 in 8..90;
    correct_pieces = 51 in 8..90;
    correct_steps = 33 in 0..90;
    correct_far = 28 in 0..90;
    correct_rate = 150 in 40..320;
    material_base = 710 in 500..1000;
    material_share = 33 in 0..100;
    fade = 228 in 140..400;
}
