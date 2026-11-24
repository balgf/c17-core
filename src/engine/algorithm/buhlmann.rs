pub const COMPARTMENT_COUNT: usize = 16;
pub const DEFAULT_GF_LOW: f64 = 0.30;
pub const DEFAULT_GF_HIGH: f64 = 0.70;
#[cfg(test)]
pub const HELIUM_HALF_TIME_SCALE: f64 = 2.645;

pub const NITROGEN_HALF_TIMES_MINUTES: [f64; COMPARTMENT_COUNT] = [
    4.0, 8.0, 12.5, 18.5, 27.0, 38.3, 54.3, 77.0, 109.0, 146.0, 187.0, 239.0, 305.0, 390.0, 498.0,
    635.0,
];

/// Standard published Bühlmann ZH-L16C helium compartment half-times (minutes),
/// using the 1a first-compartment convention (`1.51 min` paired with `4.0 min` N2).
pub const HELIUM_HALF_TIMES_MINUTES: [f64; COMPARTMENT_COUNT] = [
    1.51, 3.02, 4.72, 6.99, 10.21, 14.48, 20.53, 29.11, 41.20, 55.19, 70.69, 90.34, 115.29, 147.42,
    188.24, 240.03,
];

// Uses the 4-minute first compartment convention from the existing half-time baseline.
pub const NITROGEN_A_VALUES: [f64; COMPARTMENT_COUNT] = [
    1.2599, 1.0000, 0.8618, 0.7562, 0.6200, 0.5043, 0.4410, 0.4000, 0.3750, 0.3500, 0.3295, 0.3065,
    0.2835, 0.2610, 0.2480, 0.2327,
];

pub const NITROGEN_B_VALUES: [f64; COMPARTMENT_COUNT] = [
    0.5050, 0.6514, 0.7222, 0.7825, 0.8126, 0.8434, 0.8693, 0.8910, 0.9092, 0.9222, 0.9319, 0.9403,
    0.9477, 0.9544, 0.9602, 0.9653,
];

pub const HELIUM_A_VALUES: [f64; COMPARTMENT_COUNT] = [
    1.7424, 1.3830, 1.1919, 1.0458, 0.9220, 0.8205, 0.7305, 0.6502, 0.5950, 0.5545, 0.5333, 0.5189,
    0.5181, 0.5176, 0.5172, 0.5119,
];

pub const HELIUM_B_VALUES: [f64; COMPARTMENT_COUNT] = [
    0.4245, 0.5747, 0.6527, 0.7223, 0.7582, 0.7957, 0.8279, 0.8553, 0.8757, 0.8903, 0.8997, 0.9073,
    0.9122, 0.9171, 0.9217, 0.9267,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuhlmannCoefficients {
    pub a: f64,
    pub b: f64,
}

#[cfg(test)]
pub fn helium_half_time_minutes(nitrogen_half_time_minutes: f64) -> f64 {
    nitrogen_half_time_minutes / HELIUM_HALF_TIME_SCALE
}

#[cfg(test)]
pub fn helium_half_times_minutes() -> [f64; COMPARTMENT_COUNT] {
    HELIUM_HALF_TIMES_MINUTES
}

pub fn nitrogen_coefficients() -> [BuhlmannCoefficients; COMPARTMENT_COUNT] {
    std::array::from_fn(|index| BuhlmannCoefficients {
        a: NITROGEN_A_VALUES[index],
        b: NITROGEN_B_VALUES[index],
    })
}

pub fn helium_coefficients() -> [BuhlmannCoefficients; COMPARTMENT_COUNT] {
    std::array::from_fn(|index| BuhlmannCoefficients {
        a: HELIUM_A_VALUES[index],
        b: HELIUM_B_VALUES[index],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-10,
            "expected {actual} to be close to {expected}"
        );
    }

    #[test]
    fn defines_documented_buhlmann_baseline_constants() {
        assert_eq!(COMPARTMENT_COUNT, 16);
        assert_close(DEFAULT_GF_LOW, 0.30);
        assert_close(DEFAULT_GF_HIGH, 0.70);
        assert_close(HELIUM_HALF_TIME_SCALE, 2.645);
    }

    #[test]
    fn defines_sixteen_nitrogen_half_times() {
        assert_eq!(NITROGEN_HALF_TIMES_MINUTES.len(), COMPARTMENT_COUNT);
        assert_close(NITROGEN_HALF_TIMES_MINUTES[0], 4.0);
        assert_close(NITROGEN_HALF_TIMES_MINUTES[15], 635.0);
    }

    #[test]
    fn defines_sixteen_buhlmann_coefficient_values_for_each_gas() {
        assert_eq!(NITROGEN_A_VALUES.len(), COMPARTMENT_COUNT);
        assert_eq!(NITROGEN_B_VALUES.len(), COMPARTMENT_COUNT);
        assert_eq!(HELIUM_A_VALUES.len(), COMPARTMENT_COUNT);
        assert_eq!(HELIUM_B_VALUES.len(), COMPARTMENT_COUNT);
    }

    #[test]
    fn defines_zh_l16c_nitrogen_coefficients() {
        assert_close(NITROGEN_A_VALUES[0], 1.2599);
        assert_close(NITROGEN_B_VALUES[0], 0.5050);
        assert_close(NITROGEN_A_VALUES[4], 0.6200);
        assert_close(NITROGEN_B_VALUES[4], 0.8126);
        assert_close(NITROGEN_A_VALUES[15], 0.2327);
        assert_close(NITROGEN_B_VALUES[15], 0.9653);
    }

    #[test]
    fn defines_zh_l16c_helium_coefficients() {
        assert_close(HELIUM_A_VALUES[0], 1.7424);
        assert_close(HELIUM_B_VALUES[0], 0.4245);
        assert_close(HELIUM_A_VALUES[4], 0.9220);
        assert_close(HELIUM_B_VALUES[4], 0.7582);
        assert_close(HELIUM_A_VALUES[15], 0.5119);
        assert_close(HELIUM_B_VALUES[15], 0.9267);
    }

    #[test]
    fn returns_typed_coefficient_pairs() {
        let nitrogen = nitrogen_coefficients();
        let helium = helium_coefficients();

        assert_eq!(nitrogen.len(), COMPARTMENT_COUNT);
        assert_eq!(helium.len(), COMPARTMENT_COUNT);
        assert_eq!(
            nitrogen[0],
            BuhlmannCoefficients {
                a: NITROGEN_A_VALUES[0],
                b: NITROGEN_B_VALUES[0]
            }
        );
        assert_eq!(
            helium[15],
            BuhlmannCoefficients {
                a: HELIUM_A_VALUES[15],
                b: HELIUM_B_VALUES[15]
            }
        );
    }

    #[test]
    fn defines_published_zh_l16c_helium_half_times() {
        assert_close(helium_half_time_minutes(8.0), 8.0 / HELIUM_HALF_TIME_SCALE);

        let helium_half_times = helium_half_times_minutes();

        assert_eq!(helium_half_times.len(), COMPARTMENT_COUNT);
        assert_close(helium_half_times[0], 1.51);
        assert_close(helium_half_times[1], 3.02);
        assert_close(helium_half_times[8], 41.20);
        assert_close(helium_half_times[15], 240.03);
    }
}
