#[cfg(test)]
use super::gas::surface_air_inspired_pressures;
use super::gas::{modeled_inspired_inert_gas_pressures, selected_gas, InspiredInertGasPressures};
use super::helpers::{configured_ascent_step_meter, segment_duration_min, tissues_allow_depth};
use super::runtime::{self, RuntimeProfileSegment};
use super::settings::{GasRackEntry, GlobalSettings};
#[cfg(test)]
use super::tissue::surface_equilibrium;
use super::tissue::{update_constant_depth, update_modeled_linear_depth, TissueState};

pub const MAX_DIRECT_ASCENT_NDL_MIN: u32 = 720;

#[cfg(test)]
pub fn estimate_direct_ascent_ndl_min(
    configuration: &GlobalSettings,
    target_depth_meter: f64,
    gas_id: &str,
) -> Option<f64> {
    let surface_inspired = surface_air_inspired_pressures(&configuration.environment);
    estimate_direct_ascent_ndl_min_from_tissues(
        configuration,
        target_depth_meter,
        gas_id,
        surface_equilibrium(surface_inspired),
    )
}

pub fn estimate_direct_ascent_ndl_min_from_tissues(
    configuration: &GlobalSettings,
    target_depth_meter: f64,
    gas_id: &str,
    initial_tissues: TissueState,
) -> Option<f64> {
    let gas = selected_gas(configuration, gas_id)?;
    let depth_inspired =
        modeled_inspired_inert_gas_pressures(configuration, gas, target_depth_meter);

    for duration_min in 0..=MAX_DIRECT_ASCENT_NDL_MIN {
        if !allows_no_stop_profile(
            initial_tissues,
            depth_inspired,
            target_depth_meter,
            duration_min as f64,
            gas,
            configuration,
        ) {
            return Some(duration_min.saturating_sub(1) as f64);
        }
    }

    Some(MAX_DIRECT_ASCENT_NDL_MIN as f64)
}

#[cfg(test)]
pub fn estimate_profile_remaining_ndl_min(
    configuration: &GlobalSettings,
    segments: &[RuntimeProfileSegment],
) -> Option<f64> {
    let surface_inspired = surface_air_inspired_pressures(&configuration.environment);
    estimate_profile_remaining_ndl_min_from_tissues(
        configuration,
        segments,
        surface_equilibrium(surface_inspired),
    )
}

pub fn estimate_profile_remaining_ndl_min_from_tissues(
    configuration: &GlobalSettings,
    segments: &[RuntimeProfileSegment],
    initial_tissues: TissueState,
) -> Option<f64> {
    let profile_runtime =
        runtime::build_profile_runtime_from_tissues(configuration, segments, initial_tissues)?;
    let final_gas = selected_gas(configuration, &profile_runtime.final_gas_id)?;
    let loaded_tissues = runtime::apply_profile_runtime_from_tissues(
        configuration,
        &profile_runtime,
        initial_tissues,
    )?;
    let final_depth_inspired = modeled_inspired_inert_gas_pressures(
        configuration,
        final_gas,
        profile_runtime.final_depth_meter,
    );

    for duration_min in 0..=MAX_DIRECT_ASCENT_NDL_MIN {
        let tissues_after_extension =
            update_constant_depth(loaded_tissues, final_depth_inspired, duration_min as f64);

        if !direct_ascent_allows_surface(
            tissues_after_extension,
            profile_runtime.final_depth_meter,
            final_gas,
            configuration,
        ) {
            return Some(duration_min.saturating_sub(1) as f64);
        }
    }

    Some(MAX_DIRECT_ASCENT_NDL_MIN as f64)
}

fn allows_no_stop_profile(
    initial_tissues: TissueState,
    depth_inspired: InspiredInertGasPressures,
    target_depth_meter: f64,
    bottom_time_min: f64,
    gas: &GasRackEntry,
    configuration: &GlobalSettings,
) -> bool {
    let descent_duration_min = segment_duration_min(
        target_depth_meter,
        configuration.rates.descent_meter_per_min,
    );
    let tissues_after_descent = update_modeled_linear_depth(
        initial_tissues,
        configuration,
        gas,
        0.0,
        target_depth_meter,
        descent_duration_min,
    );
    let tissues_after_bottom =
        update_constant_depth(tissues_after_descent, depth_inspired, bottom_time_min);

    direct_ascent_allows_surface(tissues_after_bottom, target_depth_meter, gas, configuration)
}

fn direct_ascent_allows_surface(
    initial_tissues: TissueState,
    target_depth_meter: f64,
    gas: &GasRackEntry,
    configuration: &GlobalSettings,
) -> bool {
    if !tissues_allow_depth(
        &initial_tissues,
        target_depth_meter,
        configuration.conservatism.gf_high,
        &configuration.environment,
    ) {
        return false;
    }

    let ascent_rate_meter_per_min = configuration
        .rates
        .ascent_profile
        .bottom_to_first_stop_meter_per_min;

    if target_depth_meter == 0.0 {
        return tissues_allow_depth(
            &initial_tissues,
            0.0,
            configuration.conservatism.gf_high,
            &configuration.environment,
        );
    }

    let step_meter = configured_ascent_step_meter(configuration.rates.stop_interval_meter);
    let mut current_depth_meter = target_depth_meter;
    let mut tissues = initial_tissues;

    while current_depth_meter > 0.0 {
        let next_depth_meter = (current_depth_meter - step_meter).max(0.0);
        let segment_duration_min = segment_duration_min(
            current_depth_meter - next_depth_meter,
            ascent_rate_meter_per_min,
        );
        tissues = update_modeled_linear_depth(
            tissues,
            configuration,
            gas,
            current_depth_meter,
            next_depth_meter,
            segment_duration_min,
        );

        if !tissues_allow_depth(
            &tissues,
            next_depth_meter,
            configuration.conservatism.gf_high,
            &configuration.environment,
        ) {
            return false;
        }

        current_depth_meter = next_depth_meter;
    }

    true
}

#[cfg(test)]
fn estimate_instant_depth_ndl_min(
    configuration: &GlobalSettings,
    target_depth_meter: f64,
    gas_id: &str,
) -> Option<f64> {
    let gas = selected_gas(configuration, gas_id)?;
    let surface_inspired = surface_air_inspired_pressures(&configuration.environment);
    let depth_inspired =
        modeled_inspired_inert_gas_pressures(configuration, gas, target_depth_meter);
    let initial_tissues = surface_equilibrium(surface_inspired);

    for duration_min in 0..=MAX_DIRECT_ASCENT_NDL_MIN {
        let tissues = update_constant_depth(initial_tissues, depth_inspired, duration_min as f64);

        if !tissues_allow_depth(
            &tissues,
            0.0,
            configuration.conservatism.gf_high,
            &configuration.environment,
        ) {
            return Some(duration_min.saturating_sub(1) as f64);
        }
    }

    Some(MAX_DIRECT_ASCENT_NDL_MIN as f64)
}

#[cfg(test)]
mod tests {
    use super::super::runtime::RuntimeProfileSegment;
    use super::super::test_support::default_configuration;
    use super::*;

    #[test]
    fn estimates_bounded_direct_ascent_ndl_for_air_at_depth() {
        let ndl = estimate_direct_ascent_ndl_min(&default_configuration(), 30.0, "cyl_default_01")
            .expect("selected gas should exist");

        assert!(ndl > 0.0);
        assert!(ndl < MAX_DIRECT_ASCENT_NDL_MIN as f64);
    }

    #[test]
    fn ascent_descent_modeled_ndl_differs_from_instant_depth_estimate() {
        let configuration = default_configuration();

        let modeled_ndl = estimate_direct_ascent_ndl_min(&configuration, 24.0, "cyl_default_01")
            .expect("selected gas should exist");
        let instant_ndl = estimate_instant_depth_ndl_min(&configuration, 24.0, "cyl_default_01")
            .expect("selected gas should exist");

        assert!(modeled_ndl > instant_ndl);
    }

    #[test]
    fn shallower_depth_allows_longer_ndl() {
        let configuration = default_configuration();

        let shallow_ndl = estimate_direct_ascent_ndl_min(&configuration, 18.0, "cyl_default_01")
            .expect("selected gas should exist");
        let deeper_ndl = estimate_direct_ascent_ndl_min(&configuration, 30.0, "cyl_default_01")
            .expect("selected gas should exist");

        assert!(shallow_ndl > deeper_ndl);
    }

    #[test]
    fn slower_ascent_allows_more_bottom_time_than_faster_ascent() {
        let mut slower_ascent_configuration = default_configuration();
        slower_ascent_configuration
            .rates
            .ascent_profile
            .bottom_to_first_stop_meter_per_min = 3.0;
        let mut faster_ascent_configuration = default_configuration();
        faster_ascent_configuration
            .rates
            .ascent_profile
            .bottom_to_first_stop_meter_per_min = 18.0;

        let slower_ndl =
            estimate_direct_ascent_ndl_min(&slower_ascent_configuration, 30.0, "cyl_default_01")
                .expect("selected gas should exist");
        let faster_ndl =
            estimate_direct_ascent_ndl_min(&faster_ascent_configuration, 30.0, "cyl_default_01")
                .expect("selected gas should exist");

        assert!(slower_ndl > faster_ndl);
    }

    #[test]
    fn higher_gf_high_allows_longer_ndl() {
        let mut conservative_configuration = default_configuration();
        conservative_configuration.conservatism.gf_high = 0.70;
        let mut permissive_configuration = default_configuration();
        permissive_configuration.conservatism.gf_high = 0.85;

        let conservative_ndl =
            estimate_direct_ascent_ndl_min(&conservative_configuration, 30.0, "cyl_default_01")
                .expect("selected gas should exist");
        let permissive_ndl =
            estimate_direct_ascent_ndl_min(&permissive_configuration, 30.0, "cyl_default_01")
                .expect("selected gas should exist");

        assert!(permissive_ndl > conservative_ndl);
    }

    #[test]
    fn direct_ascent_fails_after_ndl_is_exceeded() {
        let configuration = default_configuration();
        let gas =
            selected_gas(&configuration, "cyl_default_01").expect("selected gas should exist");
        let surface_inspired = surface_air_inspired_pressures(&configuration.environment);
        let depth_inspired = modeled_inspired_inert_gas_pressures(&configuration, gas, 30.0);
        let initial_tissues = surface_equilibrium(surface_inspired);
        let ndl = estimate_direct_ascent_ndl_min(&configuration, 30.0, "cyl_default_01")
            .expect("selected gas should exist");

        assert!(allows_no_stop_profile(
            initial_tissues,
            depth_inspired,
            30.0,
            ndl,
            gas,
            &configuration,
        ));
        assert!(!allows_no_stop_profile(
            initial_tissues,
            depth_inspired,
            30.0,
            ndl + 1.0,
            gas,
            &configuration,
        ));
    }

    #[test]
    fn estimates_remaining_ndl_after_loaded_profile_segments() {
        let configuration = default_configuration();
        let segments = vec![
            RuntimeProfileSegment {
                target_depth_meter: 24.0,
                duration_min: 10.0,
                gas_id: "cyl_default_01".to_string(),
            },
            RuntimeProfileSegment {
                target_depth_meter: 12.0,
                duration_min: 5.0,
                gas_id: "cyl_default_01".to_string(),
            },
        ];

        let remaining_ndl = estimate_profile_remaining_ndl_min(&configuration, &segments)
            .expect("profile gases should exist");

        assert!(remaining_ndl > 0.0);
        assert!(remaining_ndl < MAX_DIRECT_ASCENT_NDL_MIN as f64);
    }

    #[test]
    fn loaded_profile_ndl_reduces_after_longer_final_segment() {
        let configuration = default_configuration();
        let shorter_profile = vec![RuntimeProfileSegment {
            target_depth_meter: 24.0,
            duration_min: 10.0,
            gas_id: "cyl_default_01".to_string(),
        }];
        let longer_profile = vec![RuntimeProfileSegment {
            target_depth_meter: 24.0,
            duration_min: 20.0,
            gas_id: "cyl_default_01".to_string(),
        }];

        let shorter_remaining_ndl =
            estimate_profile_remaining_ndl_min(&configuration, &shorter_profile)
                .expect("profile gases should exist");
        let longer_remaining_ndl =
            estimate_profile_remaining_ndl_min(&configuration, &longer_profile)
                .expect("profile gases should exist");

        assert!(shorter_remaining_ndl > longer_remaining_ndl);
    }

    #[test]
    fn loaded_profile_ndl_returns_none_when_profile_gas_is_missing() {
        let segments = vec![RuntimeProfileSegment {
            target_depth_meter: 24.0,
            duration_min: 10.0,
            gas_id: "missing_gas".to_string(),
        }];

        assert_eq!(
            estimate_profile_remaining_ndl_min(&default_configuration(), &segments),
            None
        );
    }

    #[test]
    fn returns_search_bound_when_surface_profile_never_creates_ceiling() {
        let ndl = estimate_direct_ascent_ndl_min(&default_configuration(), 0.0, "cyl_default_01")
            .expect("selected gas should exist");

        assert_eq!(ndl, MAX_DIRECT_ASCENT_NDL_MIN as f64);
    }

    #[test]
    fn returns_none_when_selected_gas_is_missing() {
        assert_eq!(
            estimate_direct_ascent_ndl_min(&default_configuration(), 30.0, "missing_gas"),
            None
        );
    }
}
