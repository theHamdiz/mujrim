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
    reduction_base = 807 in 200..1600;
    reduction_slope = 434 in 250..700;
    reduction_noisy = 575 in 300..1024;
    reduction_cut = 1489 in 400..2600;
    reduction_improving = 162 in 0..900;
    reduction_worsening = 238 in 0..1200;
    reduction_gain = 388 in 0..1024;
    reduction_line = 1060 in 0..2000;
    reduction_on_line = 695 in 0..1500;
    reduction_check = 918 in 0..2000;
    reduction_known_capture = 495 in 0..1600;
    reduction_cutoffs = 733 in 0..2000;
    reduction_quiet_merit = 11890 in 5000..24000;
    reduction_noisy_merit = 13698 in 5000..30000;
    reduction_correction = 565 in 0..1600;
    reduction_known_low = 500 in 0..1600;

    // Pruning before any move is tried.
    table_margin = 446 in 150..800;
    hopeless_base = 303 in 80..600;
    hopeless_depth = 219 in 80..500;
    ahead_depth = 67 in 30..140;
    ahead_improving = 73 in 0..160;
    ahead_gained = 39 in 0..120;
    ahead_correction = 19 in 0..80;
    ahead_share = 569 in 0..1024;
    pass_base = 4307 in 2500..6500;
    pass_depth = 357 in 150..600;
    pass_lead = 187 in 90..400;
    pass_margin = 149 in 0..320;
    pass_margin_depth = 16 in 0..45;
    capture_margin = 230 in 80..360;
    capture_improving = 49 in 0..140;

    // Skipping moves.
    enough_base = 5 in 1..10;
    enough_depth = 1113 in 500..2000;
    futile_base = 88 in 20..260;
    futile_depth = 100 in 40..200;
    futile_merit = 119 in 60..500;
    bad_merit = 6095 in 1500..9000;
    quiet_loss = 18 in 8..50;
    noisy_loss = 80 in 30..180;
    noisy_loss_merit = 85 in 30..250;

    // Extensions.
    single_margin = 976 in 400..2400;
    single_line = 929 in 0..2400;
    double_margin = 19 in 0..80;
    triple_margin = 111 in 30..260;

    // Re-searches and windows.
    deeper_base = 45 in 10..120;
    window = 24 in 6..40;
    previous_reduction_gain = 145 in 40..360;

    // Following captures.
    follow_margin = 143 in 40..320;

    // Learning.
    reward_depth = 249 in 60..360;
    reward_base = 20 in 0..300;
    reward_most = 2092 in 700..3800;
    penalty_depth = 179 in 60..400;
    penalty_base = 26 in 0..300;
    penalty_most = 1613 in 600..3600;
    refuted_share = 815 in 100..1600;
    refuted_alone = 401 in 0..1600;
    swing_share = 696 in 0..1800;
    swing_most = 874 in 200..2400;
    learn_fade = 245 in 0..900;

    // Move ordering.
    order_quiet = 386 in 100..1000;
    order_pawns = 242 in 0..700;
    order_last = 255 in 60..600;
    order_own = 268 in 60..600;
    order_fourth = 153 in 0..500;
    order_sixth = 118 in 0..500;
    order_root = 1017 in 0..4000;
    order_escape = 26 in 0..50;
    order_check = 4164 in 0..12000;
    order_lure = 3353 in 0..12000;
    order_noisy = 252 in 60..700;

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
    correct_pieces = 46 in 8..90;
    correct_steps = 32 in 0..90;
    correct_far = 26 in 0..90;
    correct_rate = 139 in 40..320;
    material_base = 689 in 500..1000;
    material_share = 35 in 0..100;
    fade = 233 in 140..400;
}
