use super::algorithm::buhlmann::{
    helium_coefficients, nitrogen_coefficients, BuhlmannCoefficients, COMPARTMENT_COUNT,
};
use super::tissue::{TissueCompartment, TissueState};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TissueCeiling {
    pub controlling_compartment_index: usize,
    pub tolerated_ambient_pressure_bar: f64,
    pub depth_meter: f64,
}

pub fn combined_coefficients(
    compartment: TissueCompartment,
    compartment_index: usize,
) -> BuhlmannCoefficients {
    let nitrogen_pressure = compartment.nitrogen_bar;
    let helium_pressure = compartment.helium_bar;
    let total_inert_pressure = nitrogen_pressure + helium_pressure;

    if total_inert_pressure <= 0.0 {
        return BuhlmannCoefficients { a: 0.0, b: 1.0 };
    }

    let nitrogen = nitrogen_coefficients()[compartment_index];
    let helium = helium_coefficients()[compartment_index];

    BuhlmannCoefficients {
        a: weighted_average(
            nitrogen_pressure,
            nitrogen.a,
            helium_pressure,
            helium.a,
            total_inert_pressure,
        ),
        b: weighted_average(
            nitrogen_pressure,
            nitrogen.b,
            helium_pressure,
            helium.b,
            total_inert_pressure,
        ),
    }
}

#[cfg(test)]
pub fn raw_tolerated_ambient_pressure_bar(
    compartment: TissueCompartment,
    compartment_index: usize,
) -> f64 {
    let coefficients = combined_coefficients(compartment, compartment_index);
    let total_inert_pressure = compartment.nitrogen_bar + compartment.helium_bar;

    (total_inert_pressure - coefficients.a) * coefficients.b
}

pub fn gradient_factor_tolerated_ambient_pressure_bar(
    compartment: TissueCompartment,
    compartment_index: usize,
    gradient_factor: f64,
) -> f64 {
    let coefficients = combined_coefficients(compartment, compartment_index);
    let total_inert_pressure = compartment.nitrogen_bar + compartment.helium_bar;
    let denominator = 1.0 + gradient_factor * ((1.0 / coefficients.b) - 1.0);

    (total_inert_pressure - gradient_factor * coefficients.a) / denominator
}

pub fn ceiling_depth_meter(
    tolerated_ambient_pressure_bar: f64,
    surface_pressure_bar: f64,
    water_density_kg_l: f64,
) -> f64 {
    if tolerated_ambient_pressure_bar <= surface_pressure_bar || water_density_kg_l <= 0.0 {
        return 0.0;
    }

    (tolerated_ambient_pressure_bar - surface_pressure_bar) * 10.0 / water_density_kg_l
}

pub fn tissue_ceiling(
    tissues: &TissueState,
    surface_pressure_bar: f64,
    water_density_kg_l: f64,
    gradient_factor: f64,
) -> TissueCeiling {
    let mut ceiling = TissueCeiling {
        controlling_compartment_index: 0,
        tolerated_ambient_pressure_bar: f64::NEG_INFINITY,
        depth_meter: 0.0,
    };

    for compartment_index in 0..COMPARTMENT_COUNT {
        let tolerated_ambient_pressure_bar = gradient_factor_tolerated_ambient_pressure_bar(
            tissues.compartments[compartment_index],
            compartment_index,
            gradient_factor,
        );
        let depth_meter = ceiling_depth_meter(
            tolerated_ambient_pressure_bar,
            surface_pressure_bar,
            water_density_kg_l,
        );

        if tolerated_ambient_pressure_bar > ceiling.tolerated_ambient_pressure_bar {
            ceiling = TissueCeiling {
                controlling_compartment_index: compartment_index,
                tolerated_ambient_pressure_bar,
                depth_meter,
            };
        }
    }

    ceiling
}

fn weighted_average(
    first_weight: f64,
    first_value: f64,
    second_weight: f64,
    second_value: f64,
    total_weight: f64,
) -> f64 {
    ((first_weight * first_value) + (second_weight * second_value)) / total_weight
}

#[cfg(test)]
mod tests {
    use super::super::algorithm::buhlmann::{helium_coefficients, nitrogen_coefficients};
    use super::super::gas::InspiredInertGasPressures;
    use super::super::tissue::surface_equilibrium;
    use super::*;

    const SURFACE_PRESSURE_BAR: f64 = 1.013;
    const WATER_DENSITY_KG_L: f64 = 1.03;
    const GF_HIGH: f64 = 0.70;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {actual} to be close to {expected}"
        );
    }

    fn surface_air() -> InspiredInertGasPressures {
        InspiredInertGasPressures {
            ambient_pressure_bar: SURFACE_PRESSURE_BAR,
            inspired_pressure_bar: 0.9563,
            nitrogen_bar: 0.9563 * 0.79,
            helium_bar: 0.0,
        }
    }

    fn tissue_state_with_first_compartment(first_compartment: TissueCompartment) -> TissueState {
        let mut compartments = [TissueCompartment {
            nitrogen_bar: 0.0,
            helium_bar: 0.0,
        }; COMPARTMENT_COUNT];
        compartments[0] = first_compartment;

        TissueState { compartments }
    }

    #[test]
    fn surface_equilibrium_has_no_ceiling() {
        let tissues = surface_equilibrium(surface_air());

        let ceiling = tissue_ceiling(&tissues, SURFACE_PRESSURE_BAR, WATER_DENSITY_KG_L, GF_HIGH);

        assert_eq!(ceiling.depth_meter, 0.0);
        assert!(ceiling.tolerated_ambient_pressure_bar <= SURFACE_PRESSURE_BAR);
    }

    #[test]
    fn nitrogen_only_tissue_uses_nitrogen_coefficients() {
        let coefficients = combined_coefficients(
            TissueCompartment {
                nitrogen_bar: 2.0,
                helium_bar: 0.0,
            },
            3,
        );

        assert_eq!(coefficients, nitrogen_coefficients()[3]);
    }

    #[test]
    fn helium_mix_uses_tissue_weighted_coefficients() {
        let compartment = TissueCompartment {
            nitrogen_bar: 2.0,
            helium_bar: 1.0,
        };
        let coefficients = combined_coefficients(compartment, 0);
        let nitrogen = nitrogen_coefficients()[0];
        let helium = helium_coefficients()[0];

        assert_close(coefficients.a, ((2.0 * nitrogen.a) + helium.a) / 3.0);
        assert_close(coefficients.b, ((2.0 * nitrogen.b) + helium.b) / 3.0);
    }

    #[test]
    fn raw_ceiling_matches_buhlmann_m_value_inversion() {
        let compartment = TissueCompartment {
            nitrogen_bar: 3.0,
            helium_bar: 0.0,
        };
        let coefficients = nitrogen_coefficients()[0];

        assert_close(
            raw_tolerated_ambient_pressure_bar(compartment, 0),
            (3.0 - coefficients.a) * coefficients.b,
        );
    }

    #[test]
    fn full_gradient_factor_matches_raw_ceiling() {
        let compartment = TissueCompartment {
            nitrogen_bar: 3.0,
            helium_bar: 0.0,
        };

        assert_close(
            gradient_factor_tolerated_ambient_pressure_bar(compartment, 0, 1.0),
            raw_tolerated_ambient_pressure_bar(compartment, 0),
        );
    }

    #[test]
    fn higher_tissue_tension_produces_deeper_ceiling() {
        let lower_tension = tissue_state_with_first_compartment(TissueCompartment {
            nitrogen_bar: 3.0,
            helium_bar: 0.0,
        });
        let higher_tension = tissue_state_with_first_compartment(TissueCompartment {
            nitrogen_bar: 4.0,
            helium_bar: 0.0,
        });

        let lower_ceiling = tissue_ceiling(
            &lower_tension,
            SURFACE_PRESSURE_BAR,
            WATER_DENSITY_KG_L,
            GF_HIGH,
        );
        let higher_ceiling = tissue_ceiling(
            &higher_tension,
            SURFACE_PRESSURE_BAR,
            WATER_DENSITY_KG_L,
            GF_HIGH,
        );

        assert!(higher_ceiling.depth_meter > lower_ceiling.depth_meter);
    }

    #[test]
    fn lower_gradient_factor_is_more_conservative() {
        let tissues = tissue_state_with_first_compartment(TissueCompartment {
            nitrogen_bar: 4.0,
            helium_bar: 0.0,
        });

        let gf_low_ceiling =
            tissue_ceiling(&tissues, SURFACE_PRESSURE_BAR, WATER_DENSITY_KG_L, 0.30);
        let gf_high_ceiling =
            tissue_ceiling(&tissues, SURFACE_PRESSURE_BAR, WATER_DENSITY_KG_L, 0.70);

        assert!(gf_low_ceiling.depth_meter > gf_high_ceiling.depth_meter);
    }
}
