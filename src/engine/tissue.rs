use std::f64::consts::LN_2;

use super::algorithm::buhlmann::{
    COMPARTMENT_COUNT, HELIUM_HALF_TIMES_MINUTES, NITROGEN_HALF_TIMES_MINUTES,
};
use super::gas::{
    ccr_setpoint_transition_depths_meter, inspired_inert_gas_pressures, modeled_gas_pressures,
    modeled_inspired_inert_gas_pressures, surface_air_inspired_pressures,
    InspiredInertGasPressures,
};
use super::runtime::TissueSnapshot;
use super::settings::{EnvironmentSettings, GasRackEntry, GlobalSettings};

const DEPTH_TOLERANCE_METER: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TissueCompartment {
    pub nitrogen_bar: f64,
    pub helium_bar: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TissueState {
    pub compartments: [TissueCompartment; COMPARTMENT_COUNT],
}

pub fn surface_equilibrium(inspired: InspiredInertGasPressures) -> TissueState {
    TissueState {
        compartments: [TissueCompartment {
            nitrogen_bar: inspired.nitrogen_bar,
            helium_bar: inspired.helium_bar,
        }; COMPARTMENT_COUNT],
    }
}

/// Applies constant-depth Haldane off-gassing at the surface breathing ambient air.
pub fn surface_interval_offgas(
    initial_state: TissueState,
    environment: &EnvironmentSettings,
    duration_min: f64,
) -> TissueState {
    if duration_min <= 0.0 || !duration_min.is_finite() {
        return initial_state;
    }

    let surface_inspired = surface_air_inspired_pressures(environment);
    update_constant_depth(initial_state, surface_inspired, duration_min)
}

/// Reconstructs a 16-compartment [`TissueState`] from a serialized [`TissueSnapshot`].
///
/// Returns `None` if `snapshot` does not contain exactly 16 ordered compartments (`1..=16`)
/// with finite, non-negative nitrogen and helium tensions.
pub fn tissue_state_from_snapshot(snapshot: &TissueSnapshot) -> Option<TissueState> {
    if snapshot.compartments.len() != COMPARTMENT_COUNT {
        return None;
    }

    for (index, compartment) in snapshot.compartments.iter().enumerate() {
        if compartment.compartment_number != index + 1
            || !compartment.nitrogen_bar.is_finite()
            || compartment.nitrogen_bar < 0.0
            || !compartment.helium_bar.is_finite()
            || compartment.helium_bar < 0.0
        {
            return None;
        }
    }

    let compartments = std::array::from_fn(|index| TissueCompartment {
        nitrogen_bar: snapshot.compartments[index].nitrogen_bar,
        helium_bar: snapshot.compartments[index].helium_bar,
    });
    Some(TissueState { compartments })
}

pub fn update_constant_depth(
    initial_state: TissueState,
    inspired: InspiredInertGasPressures,
    duration_min: f64,
) -> TissueState {
    if duration_min == 0.0 {
        return initial_state;
    }

    TissueState {
        compartments: std::array::from_fn(|index| {
            let initial_compartment = initial_state.compartments[index];
            let nitrogen_half_time = NITROGEN_HALF_TIMES_MINUTES[index];
            let helium_half_time = HELIUM_HALF_TIMES_MINUTES[index];

            TissueCompartment {
                nitrogen_bar: haldane_constant_depth_pressure(
                    initial_compartment.nitrogen_bar,
                    inspired.nitrogen_bar,
                    nitrogen_half_time,
                    duration_min,
                ),
                helium_bar: haldane_constant_depth_pressure(
                    initial_compartment.helium_bar,
                    inspired.helium_bar,
                    helium_half_time,
                    duration_min,
                ),
            }
        }),
    }
}

pub fn update_linear_depth(
    initial_state: TissueState,
    start_inspired: InspiredInertGasPressures,
    end_inspired: InspiredInertGasPressures,
    duration_min: f64,
) -> TissueState {
    if duration_min == 0.0 {
        return initial_state;
    }

    TissueState {
        compartments: std::array::from_fn(|index| {
            let initial_compartment = initial_state.compartments[index];
            let nitrogen_half_time = NITROGEN_HALF_TIMES_MINUTES[index];
            let helium_half_time = HELIUM_HALF_TIMES_MINUTES[index];

            TissueCompartment {
                nitrogen_bar: schreiner_linear_pressure(
                    initial_compartment.nitrogen_bar,
                    start_inspired.nitrogen_bar,
                    end_inspired.nitrogen_bar,
                    nitrogen_half_time,
                    duration_min,
                ),
                helium_bar: schreiner_linear_pressure(
                    initial_compartment.helium_bar,
                    start_inspired.helium_bar,
                    end_inspired.helium_bar,
                    helium_half_time,
                    duration_min,
                ),
            }
        }),
    }
}

pub fn update_modeled_linear_depth(
    initial_state: TissueState,
    configuration: &GlobalSettings,
    gas: &GasRackEntry,
    start_depth_meter: f64,
    end_depth_meter: f64,
    duration_min: f64,
) -> TissueState {
    let depth_change_meter = (end_depth_meter - start_depth_meter).abs();

    if duration_min == 0.0 || depth_change_meter <= DEPTH_TOLERANCE_METER {
        let start_inspired =
            modeled_inspired_inert_gas_pressures(configuration, gas, start_depth_meter);
        let end_inspired =
            modeled_inspired_inert_gas_pressures(configuration, gas, end_depth_meter);
        return update_linear_depth(initial_state, start_inspired, end_inspired, duration_min);
    }

    let minimum_depth_meter = start_depth_meter.min(end_depth_meter);
    let maximum_depth_meter = start_depth_meter.max(end_depth_meter);
    let mut transition_depths = ccr_setpoint_transition_depths_meter(configuration, gas)
        .into_iter()
        .filter(|depth_meter| {
            *depth_meter > minimum_depth_meter + DEPTH_TOLERANCE_METER
                && *depth_meter < maximum_depth_meter - DEPTH_TOLERANCE_METER
        })
        .collect::<Vec<_>>();
    if end_depth_meter < start_depth_meter {
        transition_depths.reverse();
    }

    let mut partition_depths = Vec::with_capacity(transition_depths.len() + 2);
    partition_depths.push(start_depth_meter);
    partition_depths.extend(transition_depths);
    partition_depths.push(end_depth_meter);

    partition_depths
        .windows(2)
        .fold(initial_state, |tissues, interval| {
            let interval_start_depth_meter = interval[0];
            let interval_end_depth_meter = interval[1];
            let interval_duration_min = duration_min
                * (interval_end_depth_meter - interval_start_depth_meter).abs()
                / depth_change_meter;
            let midpoint_depth_meter =
                (interval_start_depth_meter + interval_end_depth_meter) / 2.0;
            let uses_raw_diluent = modeled_gas_pressures(configuration, gas, midpoint_depth_meter)
                .shallow_diluent_fallback_active;
            let pressure_at = |depth_meter| {
                if uses_raw_diluent {
                    inspired_inert_gas_pressures(depth_meter, &configuration.environment, gas)
                } else {
                    modeled_inspired_inert_gas_pressures(configuration, gas, depth_meter)
                }
            };

            update_linear_depth(
                tissues,
                pressure_at(interval_start_depth_meter),
                pressure_at(interval_end_depth_meter),
                interval_duration_min,
            )
        })
}

pub fn haldane_constant_depth_pressure(
    initial_pressure_bar: f64,
    inspired_pressure_bar: f64,
    half_time_min: f64,
    duration_min: f64,
) -> f64 {
    inspired_pressure_bar
        + (initial_pressure_bar - inspired_pressure_bar)
            * (-LN_2 * duration_min / half_time_min).exp()
}

pub fn schreiner_linear_pressure(
    initial_pressure_bar: f64,
    start_inspired_pressure_bar: f64,
    end_inspired_pressure_bar: f64,
    half_time_min: f64,
    duration_min: f64,
) -> f64 {
    if duration_min == 0.0 {
        return initial_pressure_bar;
    }

    let gas_decay_constant = LN_2 / half_time_min;
    let inspired_pressure_rate_bar_min =
        (end_inspired_pressure_bar - start_inspired_pressure_bar) / duration_min;

    end_inspired_pressure_bar
        - (inspired_pressure_rate_bar_min / gas_decay_constant)
        - (start_inspired_pressure_bar
            - initial_pressure_bar
            - (inspired_pressure_rate_bar_min / gas_decay_constant))
            * (-gas_decay_constant * duration_min).exp()
}

#[cfg(test)]
mod tests {
    use super::super::gas::{
        ccr_diluent_setpoint_crossover_depth_meter, ccr_shallow_setpoint_fallback_depth_meter,
        inspired_inert_gas_pressures, modeled_inspired_inert_gas_pressures,
        InspiredInertGasPressures,
    };
    use super::super::settings::{
        AltitudeMode, EnvironmentSettings, GasRackEntry, GasUsageType, RebreatherMode,
    };
    use super::super::test_support::default_configuration;
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {actual} to be close to {expected}"
        );
    }

    fn surface_air() -> InspiredInertGasPressures {
        InspiredInertGasPressures {
            ambient_pressure_bar: 1.013,
            inspired_pressure_bar: 0.9563,
            nitrogen_bar: 0.9563 * 0.79,
            helium_bar: 0.0,
        }
    }

    fn air_at_30_meters() -> InspiredInertGasPressures {
        InspiredInertGasPressures {
            ambient_pressure_bar: 4.103,
            inspired_pressure_bar: 4.0463,
            nitrogen_bar: 4.0463 * 0.79,
            helium_bar: 0.0,
        }
    }

    fn default_environment() -> EnvironmentSettings {
        EnvironmentSettings {
            altitude_mode: AltitudeMode::Manual,
            elevation_meters: 0.0,
            assume_tissue_equilibration: true,
            surface_pressure_bar: 1.013,
            water_density_kg_l: 1.03,
            lung_vapor_pressure_bar: 0.0567,
        }
    }

    fn air_gas() -> GasRackEntry {
        GasRackEntry {
            id: "cyl_default_01".to_string(),
            name: "Air Bottom Baseline".to_string(),
            f_o2: 0.21,
            f_he: 0.0,
            f_n2: 0.79,
            usage_type: GasUsageType::Bottom,
            switch_depth_meter: 0.0,
            max_operating_depth_meter: 54.0,
            is_diluent: true,
            is_bailout: false,
            tank_volume_liter: None,
            start_pressure_bar: None,
        }
    }

    fn trimix_gas() -> GasRackEntry {
        GasRackEntry {
            id: "trimix_18_45".to_string(),
            name: "Trimix 18/45".to_string(),
            f_o2: 0.18,
            f_he: 0.45,
            f_n2: 0.37,
            usage_type: GasUsageType::Bottom,
            switch_depth_meter: 0.0,
            max_operating_depth_meter: 80.0,
            is_diluent: true,
            is_bailout: false,
            tank_volume_liter: None,
            start_pressure_bar: None,
        }
    }

    #[test]
    fn initializes_all_compartments_at_surface_equilibrium() {
        let tissues = surface_equilibrium(surface_air());

        assert_eq!(tissues.compartments.len(), COMPARTMENT_COUNT);

        for compartment in tissues.compartments {
            assert_close(compartment.nitrogen_bar, 0.9563 * 0.79);
            assert_close(compartment.helium_bar, 0.0);
        }
    }

    #[test]
    fn zero_duration_constant_depth_exposure_does_not_change_tissues() {
        let initial_tissues = surface_equilibrium(surface_air());
        let updated_tissues = update_constant_depth(initial_tissues, air_at_30_meters(), 0.0);

        assert_eq!(updated_tissues, initial_tissues);
    }

    #[test]
    fn zero_duration_linear_depth_exposure_does_not_change_tissues() {
        let initial_tissues = surface_equilibrium(surface_air());
        let updated_tissues =
            update_linear_depth(initial_tissues, surface_air(), air_at_30_meters(), 0.0);

        assert_eq!(updated_tissues, initial_tissues);
    }

    #[test]
    fn air_exposure_at_depth_loads_fast_nitrogen_compartments_more_than_slow_ones() {
        let initial_tissues = surface_equilibrium(surface_air());
        let updated_tissues = update_constant_depth(initial_tissues, air_at_30_meters(), 20.0);
        let first_compartment = updated_tissues.compartments[0];
        let last_compartment = updated_tissues.compartments[COMPARTMENT_COUNT - 1];

        assert!(first_compartment.nitrogen_bar > last_compartment.nitrogen_bar);
        assert!(last_compartment.nitrogen_bar > initial_tissues.compartments[0].nitrogen_bar);
    }

    #[test]
    fn air_exposure_keeps_helium_loading_at_zero() {
        let initial_tissues = surface_equilibrium(surface_air());
        let updated_tissues = update_constant_depth(initial_tissues, air_at_30_meters(), 20.0);

        for compartment in updated_tissues.compartments {
            assert_close(compartment.helium_bar, 0.0);
        }
    }

    #[test]
    fn one_half_time_moves_halfway_to_inspired_pressure() {
        let updated_pressure = haldane_constant_depth_pressure(1.0, 3.0, 10.0, 10.0);

        assert_close(updated_pressure, 2.0);
    }

    #[test]
    fn linear_depth_update_matches_haldane_when_pressures_do_not_change() {
        let initial_tissues = surface_equilibrium(surface_air());
        let linear_tissues = update_linear_depth(
            initial_tissues,
            air_at_30_meters(),
            air_at_30_meters(),
            20.0,
        );
        let constant_tissues = update_constant_depth(initial_tissues, air_at_30_meters(), 20.0);

        assert_close(
            linear_tissues.compartments[0].nitrogen_bar,
            constant_tissues.compartments[0].nitrogen_bar,
        );
        assert_close(
            linear_tissues.compartments[COMPARTMENT_COUNT - 1].nitrogen_bar,
            constant_tissues.compartments[COMPARTMENT_COUNT - 1].nitrogen_bar,
        );
    }

    #[test]
    fn descent_segment_loads_tissues_more_than_staying_at_surface() {
        let environment = default_environment();
        let gas = air_gas();
        let surface = inspired_inert_gas_pressures(0.0, &environment, &gas);
        let depth = inspired_inert_gas_pressures(30.0, &environment, &gas);
        let initial_tissues = surface_equilibrium(surface);

        let descent_tissues = update_linear_depth(initial_tissues, surface, depth, 3.0);
        let surface_tissues = update_constant_depth(initial_tissues, surface, 3.0);

        assert!(
            descent_tissues.compartments[0].nitrogen_bar
                > surface_tissues.compartments[0].nitrogen_bar
        );
    }

    #[test]
    fn ascent_segment_unloads_tissues_compared_with_staying_at_depth() {
        let environment = default_environment();
        let gas = air_gas();
        let surface = inspired_inert_gas_pressures(0.0, &environment, &gas);
        let depth = inspired_inert_gas_pressures(30.0, &environment, &gas);
        let loaded_tissues = update_constant_depth(surface_equilibrium(surface), depth, 30.0);

        let ascent_tissues = update_linear_depth(loaded_tissues, depth, surface, 3.0);
        let depth_tissues = update_constant_depth(loaded_tissues, depth, 3.0);

        assert!(
            ascent_tissues.compartments[0].nitrogen_bar
                < depth_tissues.compartments[0].nitrogen_bar
        );
    }

    #[test]
    fn linear_depth_update_tracks_nitrogen_and_helium_independently() {
        let environment = default_environment();
        let gas = trimix_gas();
        let surface = inspired_inert_gas_pressures(0.0, &environment, &gas);
        let depth = inspired_inert_gas_pressures(45.0, &environment, &gas);
        let initial_tissues = surface_equilibrium(surface);

        let updated_tissues = update_linear_depth(initial_tissues, surface, depth, 5.0);
        let first_compartment = updated_tissues.compartments[0];

        assert!(first_compartment.nitrogen_bar > initial_tissues.compartments[0].nitrogen_bar);
        assert!(first_compartment.helium_bar > initial_tissues.compartments[0].helium_bar);
        assert_ne!(first_compartment.nitrogen_bar, first_compartment.helium_bar);
    }

    #[test]
    fn modeled_linear_depth_splits_at_both_ccr_setpoint_boundaries() {
        let mut configuration = default_configuration();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        let gas = configuration.gas_rack[0].clone();
        let surface = inspired_inert_gas_pressures(0.0, &configuration.environment, &gas);
        let initial_tissues = surface_equilibrium(surface);
        let shallow_crossover_depth_meter =
            ccr_shallow_setpoint_fallback_depth_meter(&configuration)
                .expect("CCR shallow fallback crossover depth");
        let hyperoxic_crossover_depth_meter =
            ccr_diluent_setpoint_crossover_depth_meter(&configuration, &gas)
                .expect("CCR diluent floor crossover depth");
        let total_duration_min = 2.5;
        let shallow_duration_min = total_duration_min * shallow_crossover_depth_meter / 45.0;
        let fixed_duration_min = total_duration_min
            * (hyperoxic_crossover_depth_meter - shallow_crossover_depth_meter)
            / 45.0;
        let hyperoxic_duration_min = total_duration_min - shallow_duration_min - fixed_duration_min;
        let shallow_start = inspired_inert_gas_pressures(0.0, &configuration.environment, &gas);
        let shallow_end = inspired_inert_gas_pressures(
            shallow_crossover_depth_meter,
            &configuration.environment,
            &gas,
        );
        let fixed_start = modeled_inspired_inert_gas_pressures(
            &configuration,
            &gas,
            shallow_crossover_depth_meter,
        );
        let fixed_end = modeled_inspired_inert_gas_pressures(
            &configuration,
            &gas,
            hyperoxic_crossover_depth_meter,
        );
        let end = modeled_inspired_inert_gas_pressures(&configuration, &gas, 45.0);
        let expected = update_linear_depth(
            update_linear_depth(
                update_linear_depth(
                    initial_tissues,
                    shallow_start,
                    shallow_end,
                    shallow_duration_min,
                ),
                fixed_start,
                fixed_end,
                fixed_duration_min,
            ),
            fixed_end,
            end,
            hyperoxic_duration_min,
        );

        let actual = update_modeled_linear_depth(
            initial_tissues,
            &configuration,
            &gas,
            0.0,
            45.0,
            total_duration_min,
        );

        assert_eq!(actual, expected);
    }
}
