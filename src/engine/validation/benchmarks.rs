use super::super::algorithm::buhlmann;
use super::super::ceiling::{
    ceiling_depth_meter, combined_coefficients, gradient_factor_tolerated_ambient_pressure_bar,
    raw_tolerated_ambient_pressure_bar,
};
use super::super::gas::InspiredInertGasPressures;
use super::super::tissue::{
    surface_equilibrium, update_constant_depth, update_linear_depth, TissueCompartment,
};
use super::super::toxicity::{cns_percent_for_linear_exposure, otu_for_linear_exposure};

const EPSILON: f64 = 1e-9;
const SURFACE_PRESSURE_BAR: f64 = 1.013;
const WATER_DENSITY_KG_L: f64 = 1.03;
const LUNG_WATER_VAPOR_PRESSURE_BAR: f64 = 0.0567;
const AIR_NITROGEN_FRACTION: f64 = 0.79;
const AIR_HELIUM_FRACTION: f64 = 0.0;

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= EPSILON,
        "expected {actual} to be within {EPSILON} of {expected}"
    );
}

fn air_inspired_pressures(depth_meter: f64) -> InspiredInertGasPressures {
    let ambient_pressure_bar = SURFACE_PRESSURE_BAR + (depth_meter * WATER_DENSITY_KG_L) / 10.0;
    let inspired_pressure_bar = ambient_pressure_bar - LUNG_WATER_VAPOR_PRESSURE_BAR;

    InspiredInertGasPressures {
        ambient_pressure_bar,
        inspired_pressure_bar,
        nitrogen_bar: inspired_pressure_bar * AIR_NITROGEN_FRACTION,
        helium_bar: inspired_pressure_bar * AIR_HELIUM_FRACTION,
    }
}

#[test]
fn source_haldane_constant_depth_benchmark_matches_reference_values() {
    let initial_tissues = surface_equilibrium(air_inspired_pressures(0.0));
    let updated_tissues =
        update_constant_depth(initial_tissues, air_inspired_pressures(30.0), 20.0);

    assert_close(updated_tissues.compartments[0].nitrogen_bar, 3.120292625);
    assert_close(
        updated_tissues.compartments[15].nitrogen_bar,
        0.8081921318127572,
    );
    assert_close(updated_tissues.compartments[0].helium_bar, 0.0);
    assert_close(updated_tissues.compartments[15].helium_bar, 0.0);
}

#[test]
fn source_schreiner_descent_benchmark_matches_reference_values() {
    let initial_tissues = surface_equilibrium(air_inspired_pressures(0.0));
    let updated_tissues = update_linear_depth(
        initial_tissues,
        air_inspired_pressures(0.0),
        air_inspired_pressures(30.0),
        1.5,
    );

    assert_close(
        updated_tissues.compartments[0].nitrogen_bar,
        1.0469437803156074,
    );
    assert_close(
        updated_tissues.compartments[15].nitrogen_bar,
        0.7574743840186784,
    );
    assert_close(updated_tissues.compartments[0].helium_bar, 0.0);
    assert_close(updated_tissues.compartments[15].helium_bar, 0.0);
}

#[test]
fn source_ceiling_benchmark_matches_reference_values() {
    let nitrogen_only_compartment = TissueCompartment {
        nitrogen_bar: 3.0,
        helium_bar: 0.0,
    };

    let raw_tolerated_pressure = raw_tolerated_ambient_pressure_bar(nitrogen_only_compartment, 0);
    let gf_tolerated_pressure =
        gradient_factor_tolerated_ambient_pressure_bar(nitrogen_only_compartment, 0, 0.70);
    let gf_ceiling_depth = ceiling_depth_meter(
        gf_tolerated_pressure,
        SURFACE_PRESSURE_BAR,
        WATER_DENSITY_KG_L,
    );

    assert_close(raw_tolerated_pressure, 0.8787505);
    assert_close(gf_tolerated_pressure, 1.256166001174398);
    assert_close(gf_ceiling_depth, 2.360834962858234);
}

#[test]
fn source_weighted_m_value_benchmark_matches_reference_values() {
    let mixed_inert_gas_compartment = TissueCompartment {
        nitrogen_bar: 2.0,
        helium_bar: 1.0,
    };

    let coefficients = combined_coefficients(mixed_inert_gas_compartment, 0);

    assert_close(coefficients.a, 1.4207333333333334);
    assert_close(coefficients.b, 0.47816666666666663);
}

fn trimix_inspired_pressures(depth_meter: f64, f_o2: f64, f_he: f64) -> InspiredInertGasPressures {
    let f_n2 = (1.0 - f_o2 - f_he).max(0.0);
    let ambient_pressure_bar = SURFACE_PRESSURE_BAR + (depth_meter * WATER_DENSITY_KG_L) / 10.0;
    let inspired_pressure_bar = (ambient_pressure_bar - LUNG_WATER_VAPOR_PRESSURE_BAR).max(0.0);

    InspiredInertGasPressures {
        ambient_pressure_bar,
        inspired_pressure_bar,
        nitrogen_bar: inspired_pressure_bar * f_n2,
        helium_bar: inspired_pressure_bar * f_he,
    }
}

#[test]
fn source_helium_haldane_benchmark_matches_analytical_closed_form() {
    let initial = surface_equilibrium(air_inspired_pressures(0.0));
    let inspired = trimix_inspired_pressures(45.0, 0.18, 0.45);
    let duration_min = 25.0;
    let updated = update_constant_depth(initial, inspired, duration_min);

    for i in 0..buhlmann::COMPARTMENT_COUNT {
        let k_n2 = std::f64::consts::LN_2 / buhlmann::NITROGEN_HALF_TIMES_MINUTES[i];
        let p0_n2 = initial.compartments[i].nitrogen_bar;
        let expected_n2 =
            p0_n2 + (inspired.nitrogen_bar - p0_n2) * (1.0 - (-k_n2 * duration_min).exp());
        assert_close(updated.compartments[i].nitrogen_bar, expected_n2);

        let k_he = std::f64::consts::LN_2 / buhlmann::HELIUM_HALF_TIMES_MINUTES[i];
        let p0_he = initial.compartments[i].helium_bar;
        let expected_he =
            p0_he + (inspired.helium_bar - p0_he) * (1.0 - (-k_he * duration_min).exp());
        assert_close(updated.compartments[i].helium_bar, expected_he);
    }
}

#[test]
fn source_schreiner_descent_benchmark_matches_analytical_closed_form() {
    let initial = surface_equilibrium(air_inspired_pressures(0.0));
    let start_inspired = trimix_inspired_pressures(0.0, 0.18, 0.45);
    let end_inspired = trimix_inspired_pressures(60.0, 0.18, 0.45);
    let duration_min = 3.0;
    let updated = update_linear_depth(initial, start_inspired, end_inspired, duration_min);

    let r_n2 = (end_inspired.nitrogen_bar - start_inspired.nitrogen_bar) / duration_min;
    let r_he = (end_inspired.helium_bar - start_inspired.helium_bar) / duration_min;

    for i in 0..buhlmann::COMPARTMENT_COUNT {
        let k_n2 = std::f64::consts::LN_2 / buhlmann::NITROGEN_HALF_TIMES_MINUTES[i];
        let p0_n2 = initial.compartments[i].nitrogen_bar;
        let pi_n2 = start_inspired.nitrogen_bar;
        let expected_n2 = pi_n2 + r_n2 * (duration_min - 1.0 / k_n2)
            - (pi_n2 - p0_n2 - r_n2 / k_n2) * (-k_n2 * duration_min).exp();
        assert_close(updated.compartments[i].nitrogen_bar, expected_n2);

        let k_he = std::f64::consts::LN_2 / buhlmann::HELIUM_HALF_TIMES_MINUTES[i];
        let p0_he = initial.compartments[i].helium_bar;
        let pi_he = start_inspired.helium_bar;
        let expected_he = pi_he + r_he * (duration_min - 1.0 / k_he)
            - (pi_he - p0_he - r_he / k_he) * (-k_he * duration_min).exp();
        assert_close(updated.compartments[i].helium_bar, expected_he);
    }
}

#[test]
fn source_mixed_gas_gradient_factor_ceiling_matches_analytical_derivation() {
    let compartment = TissueCompartment {
        nitrogen_bar: 2.25,
        helium_bar: 1.75,
    };
    let p_total = compartment.nitrogen_bar + compartment.helium_bar;
    let gf = 0.70;

    for i in 0..buhlmann::COMPARTMENT_COUNT {
        let a_expected = (buhlmann::NITROGEN_A_VALUES[i] * compartment.nitrogen_bar
            + buhlmann::HELIUM_A_VALUES[i] * compartment.helium_bar)
            / p_total;
        let b_expected = (buhlmann::NITROGEN_B_VALUES[i] * compartment.nitrogen_bar
            + buhlmann::HELIUM_B_VALUES[i] * compartment.helium_bar)
            / p_total;

        let coeff = combined_coefficients(compartment, i);
        assert_close(coeff.a, a_expected);
        assert_close(coeff.b, b_expected);

        let raw_tol_expected = (p_total - a_expected) * b_expected;
        assert_close(
            raw_tolerated_ambient_pressure_bar(compartment, i),
            raw_tol_expected,
        );

        let gf_tol_expected = (p_total - a_expected * gf) / (1.0 + gf * ((1.0 / b_expected) - 1.0));
        assert_close(
            gradient_factor_tolerated_ambient_pressure_bar(compartment, i, gf),
            gf_tol_expected,
        );

        let expected_ceiling_depth =
            ((gf_tol_expected - SURFACE_PRESSURE_BAR) * 10.0 / WATER_DENSITY_KG_L).max(0.0);
        assert_close(
            ceiling_depth_meter(gf_tol_expected, SURFACE_PRESSURE_BAR, WATER_DENSITY_KG_L),
            expected_ceiling_depth,
        );
    }
}

#[test]
fn source_analytical_otu_and_cns_ramp_integrals_match_analytical_derivation() {
    let p1 = 0.8;
    let p2 = 1.6;
    let duration = 12.0;
    let computed_otu = otu_for_linear_exposure(p1, p2, duration);
    let u1 = (p1 - 0.5) / 0.5;
    let u2 = (p2 - 0.5) / 0.5;
    let analytical_otu =
        (3.0 / 11.0) * (duration / (p2 - p1)) * (u2.powf(11.0 / 6.0) - u1.powf(11.0 / 6.0));
    assert_close(computed_otu, analytical_otu);

    let flat_otu = otu_for_linear_exposure(1.4, 1.4, 10.0);
    let expected_flat_otu = 10.0 * ((1.4 - 0.5) / 0.5_f64).powf(5.0 / 6.0);
    assert_close(flat_otu, expected_flat_otu);

    let flat_cns = cns_percent_for_linear_exposure(1.4, 1.4, 15.0);
    let expected_flat_cns = (15.0 / 150.0) * 100.0;
    assert_close(flat_cns, expected_flat_cns);
}
