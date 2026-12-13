mod bailout;
mod contingency;
mod contracts;

pub use super::error::PlanError;
pub use contingency::{
    calculate_contingencies, calculate_contingencies_from_snapshot,
    calculate_repetitive_dive_contingencies, ContingencyCalculatedPlan, ContingencyCategory,
    ContingencyOutcome, ContingencyPlanResult, ContingencyScenarioKind, ContingencyScenarioResult,
};
pub use contracts::{
    BailoutGasVolumeEvent, BailoutGasVolumePlan, BailoutGasVolumeTotal, BailoutPlanResult,
    DivePlanRequest, DivePlanResult, DiveProfileSegmentInput, GasAdequacyStatus,
    GasCylinderAccounting, GasVolumeEvent, GasVolumePlan, GasVolumeTotal, RepetitiveDiveInput,
    RepetitiveDiveOutput, RepetitiveDivePlanRequest, RepetitiveDivePlanResult,
    SquareDiveProfileInput, TurnPressureDriver, TurnPressurePlan,
};

use super::algorithm::buhlmann;
use super::environment::standard_surface_pressure_bar;
use super::gas::{gas_po2_at_depth_bar, surface_air_inspired_pressures};
use super::gas_volume::{
    attach_cylinder_accounting, calculate_oc_gas_volume_plan, calculate_oc_turn_pressure_plan,
};
use super::icd;
use super::ndl;
use super::runtime::{self, RuntimeEvent, RuntimeProfileSegment};
use super::schedule;
use super::settings::{AltitudeMode, GasRackEntry, GasUsageType, GlobalSettings, RebreatherMode};
use super::tissue::{
    surface_equilibrium, surface_interval_offgas, tissue_state_from_snapshot, TissueState,
};
use super::toxicity::{build_oxygen_toxicity_projection, decay_cns_percent_for_surface_interval};
use super::units::METRIC_BASE_UNITS;

const GAS_FRACTION_TOLERANCE: f64 = 1e-6;
const GAS_DEPTH_TOLERANCE_METER: f64 = 1e-6;
const GAS_PRESSURE_TOLERANCE_BAR: f64 = 1e-6;
const ENVIRONMENT_PRESSURE_TOLERANCE_BAR: f64 = 1e-6;
const INITIAL_TISSUE_LOADING_UNSUPPORTED_WARNING: &str =
    "Custom initial tissue loading is not implemented; current results assume surface-equilibrated tissues.";
const MULTI_SEGMENT_NDL_SCOPE_WARNING: &str =
    "Multi-segment no-decompression limit is estimated as remaining time at the final segment depth.";
const PROFILE_TRANSITION_HOLD_WARNING: &str =
    "Explicit profile includes ceiling-aware hold time before a shallower profile transition.";
const BAILOUT_NOT_CONFIGURED_WARNING: &str =
    "CCR bailout track is not calculated because no bailout gases are designated.";
const BAILOUT_MODEL_BOUNDARY_WARNING: &str =
    "CCR bailout track models a deepest-profile-point OC ascent.";
const BAILOUT_GAS_VOLUME_NOT_CONFIGURED_WARNING: &str =
    "CCR bailout gas volume is not calculated because Bailout RMV is not configured.";
const BAILOUT_GAS_VOLUME_BOUNDARY_WARNING: &str =
    "CCR bailout gas volume uses RMV times average ambient pressure times event duration; reserves and cylinder sizing are not modeled.";

/// Calculates a complete technical decompression dive plan from a metric request contract.
///
/// Returns a [`DivePlanResult`] containing decompression stops, tissue saturation snapshots,
/// gas switch schedules, toxicity projections, and emergency bailout tracks if configured.
///
/// # Errors
///
/// Returns [`PlanError`] if request parameters violate physiological or mathematical model
/// constraints (e.g. invalid gas fractions, missing diluents, impossible ascent rates,
/// or elevation limits).
pub fn calculate_plan(request: DivePlanRequest) -> Result<DivePlanResult, PlanError> {
    validate_plan_request(&request)?;
    let surface_inspired = surface_air_inspired_pressures(&request.configuration.environment);
    let initial_tissues = surface_equilibrium(surface_inspired);
    calculate_plan_from_tissues(&request, initial_tissues)
}

/// Calculates a multi-dive repetitive day schedule carrying 16-compartment N₂ and He residual
/// loading, NOAA 90-minute CNS% surface decay, cumulative daily OTU, and rolled-up gas volumes
/// across successive dives separated by surface intervals.
///
/// # Errors
///
/// Returns [`PlanError`] if `request.dives` is empty, a surface interval for Dive 2+ is missing
/// or non-positive, or any dive violates physiological or configuration constraints.
pub fn calculate_repetitive_plan(
    request: RepetitiveDivePlanRequest,
) -> Result<RepetitiveDivePlanResult, PlanError> {
    validate_repetitive_plan_request(&request)?;

    let surface_inspired = surface_air_inspired_pressures(&request.configuration.environment);
    let mut current_tissues = surface_equilibrium(surface_inspired);
    let mut current_cns = 0.0;
    let mut current_otu = 0.0;
    let mut dives = Vec::with_capacity(request.dives.len());
    let mut total_dive_runtime_min = 0.0;
    let mut total_surface_interval_min = 0.0;
    let mut peak_cns_percent = 0.0_f64;
    let mut rolled_gas_totals: Vec<GasVolumeTotal> = Vec::new();
    let mut any_gas_volume = false;

    for (index, dive_input) in request.dives.iter().enumerate() {
        let dive_number = index + 1;
        let surface_interval_before_min = if index == 0 {
            0.0
        } else {
            let si = dive_input.surface_interval_min.unwrap_or(0.0);
            current_tissues =
                surface_interval_offgas(current_tissues, &request.configuration.environment, si);
            current_cns = decay_cns_percent_for_surface_interval(current_cns, si);
            total_surface_interval_min += si;
            si
        };

        let dive_request = DivePlanRequest {
            configuration: request.configuration.clone(),
            dive_profile: dive_input.dive_profile.clone(),
        };
        let plan = calculate_plan_from_tissues(&dive_request, current_tissues)?;
        let dive_runtime = runtime::total_runtime_min(&plan.runtime_timeline);
        total_dive_runtime_min += dive_runtime;

        let toxicity = build_oxygen_toxicity_projection(&plan.runtime_exposures);
        let starting_cns_percent = current_cns;
        let dive_cns_percent = toxicity.as_ref().map_or(0.0, |tox| tox.total_cns_percent);
        let ending_cns_percent = starting_cns_percent + dive_cns_percent;
        let starting_otu = current_otu;
        let dive_otu = toxicity.as_ref().map_or(0.0, |tox| tox.total_otu);
        let ending_otu = starting_otu + dive_otu;

        peak_cns_percent = peak_cns_percent.max(ending_cns_percent);
        current_cns = ending_cns_percent;
        current_otu = ending_otu;

        if let Some(volume_plan) = &plan.gas_volume_plan {
            any_gas_volume = true;
            for total in &volume_plan.gas_totals {
                if let Some(existing) = rolled_gas_totals
                    .iter_mut()
                    .find(|entry| entry.gas_id == total.gas_id)
                {
                    existing.surface_volume_liter += total.surface_volume_liter;
                } else {
                    rolled_gas_totals.push(GasVolumeTotal {
                        gas_id: total.gas_id.clone(),
                        surface_volume_liter: total.surface_volume_liter,
                        cylinder: None,
                    });
                }
            }
        }

        current_tissues = plan
            .tissue_snapshots
            .last()
            .and_then(tissue_state_from_snapshot)
            .ok_or_else(|| {
                PlanError::new(format!(
                    "Unable to extract ending tissue state from Dive {dive_number}."
                ))
            })?;

        dives.push(RepetitiveDiveOutput {
            dive_number,
            surface_interval_before_min,
            starting_cns_percent,
            dive_cns_percent,
            ending_cns_percent,
            starting_otu,
            dive_otu,
            ending_otu,
            plan,
        });
    }

    let (total_gas_totals, total_surface_volume_liter) = if any_gas_volume {
        let sum = rolled_gas_totals
            .iter()
            .map(|total| total.surface_volume_liter)
            .sum();
        (Some(rolled_gas_totals), Some(sum))
    } else {
        (None, None)
    };

    Ok(RepetitiveDivePlanResult {
        dives,
        total_dive_runtime_min,
        total_surface_interval_min,
        peak_cns_percent,
        total_daily_otu: current_otu,
        total_gas_totals,
        total_surface_volume_liter,
    })
}

/// Validates a [`RepetitiveDivePlanRequest`] including surface intervals and every dive profile.
///
/// # Errors
///
/// Returns [`PlanError`] on empty dive lists, invalid surface intervals, or invalid dive inputs.
pub fn validate_repetitive_plan_request(
    request: &RepetitiveDivePlanRequest,
) -> Result<(), PlanError> {
    if request.dives.is_empty() {
        return Err(PlanError::new(
            "Repetitive dive plan requires at least one dive.",
        ));
    }

    for (index, dive) in request.dives.iter().enumerate() {
        let dive_number = index + 1;
        if index > 0 {
            match dive.surface_interval_min {
                Some(si) if is_positive_finite(si) => {}
                _ => {
                    return Err(PlanError::new(format!(
                        "Dive {dive_number} requires a surface interval greater than 0 minutes."
                    )));
                }
            }
        } else if let Some(si) = dive.surface_interval_min {
            if !si.is_finite() || si < 0.0 {
                return Err(PlanError::new(
                    "Dive 1 surface interval must be zero or omitted.",
                ));
            }
        }

        let single_request = DivePlanRequest {
            configuration: request.configuration.clone(),
            dive_profile: dive.dive_profile.clone(),
        };
        validate_plan_request(&single_request)
            .map_err(|err| PlanError::new(format!("Dive {dive_number}: {err}")))?;
    }

    Ok(())
}

fn calculate_plan_from_tissues(
    request: &DivePlanRequest,
    initial_tissues: TissueState,
) -> Result<DivePlanResult, PlanError> {
    let configuration = &request.configuration;
    let profile_segments = normalized_profile_segments(&request.dive_profile)?;
    let initial_profile_segment = profile_segments
        .first()
        .ok_or_else(|| PlanError::new("Dive profile requires at least one segment."))?;
    let is_explicit_multi_segment_profile = profile_segments.len() > 1;
    let no_decompression_limit_min = if is_explicit_multi_segment_profile {
        let ndl_segments = profile_segments
            .iter()
            .map(|segment| RuntimeProfileSegment {
                target_depth_meter: segment.target_depth_meter,
                duration_min: segment.duration_min,
                gas_id: segment.gas_id.clone(),
            })
            .collect::<Vec<_>>();

        Some(
            ndl::estimate_profile_remaining_ndl_min_from_tissues(
                configuration,
                &ndl_segments,
                initial_tissues,
            )
            .ok_or_else(|| {
                PlanError::new("Unable to estimate no-decompression limit for this profile.")
            })?,
        )
    } else {
        Some(
            ndl::estimate_direct_ascent_ndl_min_from_tissues(
                configuration,
                initial_profile_segment.target_depth_meter,
                &initial_profile_segment.gas_id,
                initial_tissues,
            )
            .ok_or_else(|| {
                PlanError::new("Selected dive profile gas is not present in the gas rack.")
            })?,
        )
    };
    let schedule_segments = profile_segments
        .iter()
        .map(|segment| schedule::DiveProfileSegment {
            target_depth_meter: segment.target_depth_meter,
            duration_min: segment.duration_min,
            gas_id: segment.gas_id.clone(),
        })
        .collect::<Vec<_>>();

    let profile_runtime_segments = schedule_segments
        .iter()
        .map(|segment| runtime::RuntimeProfileSegment {
            target_depth_meter: segment.target_depth_meter,
            duration_min: segment.duration_min,
            gas_id: segment.gas_id.clone(),
        })
        .collect::<Vec<_>>();
    let profile_runtime = runtime::build_profile_runtime_from_tissues(
        configuration,
        &profile_runtime_segments,
        initial_tissues,
    )
    .ok_or_else(|| PlanError::new("Unable to build runtime profile for dive segments."))?;
    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Oc) {
        if let Some(profile_exposures) =
            runtime::build_runtime_exposures(configuration, &profile_runtime.events)
        {
            for exposure in &profile_exposures {
                if exposure.duration_min.unwrap_or(0.0) > 0.0
                    && exposure.min_oxygen_bar + GAS_PRESSURE_TOLERANCE_BAR
                        < configuration.gas_thresholds.po2_min_bar
                {
                    let gas_name = configuration
                        .gas_rack
                        .iter()
                        .find(|g| g.id == exposure.gas_id)
                        .map_or(exposure.gas_id.as_str(), |g| g.name.as_str());
                    return Err(PlanError::new(format!(
                        "Open-circuit profile encounters hypoxic breathing gas '{gas_name}' (pO2 {:.3} bar < minimum limit {:.2} bar) at {:.1} m.",
                        exposure.min_oxygen_bar,
                        configuration.gas_thresholds.po2_min_bar,
                        exposure.exposure_depth_meter,
                    )));
                }
            }
        }
    }

    let planned_ascent = schedule::plan_profile_ascent_from_tissues_with_runtime(
        configuration,
        &schedule_segments,
        initial_tissues,
    )
    .ok_or_else(|| {
        PlanError::new("Unable to calculate a decompression schedule for this profile.")
    })?;
    let tissue_snapshots = runtime::build_tissue_snapshots_from_state(
        configuration,
        initial_tissues,
        0.0,
        0.0,
        &planned_ascent.runtime_timeline,
    )
    .ok_or_else(|| PlanError::new("Unable to build tissue snapshots for this profile."))?;
    let runtime_exposures =
        runtime::build_runtime_exposures(configuration, &planned_ascent.runtime_timeline)
            .ok_or_else(|| {
                PlanError::new("Unable to build runtime gas exposure rows for this profile.")
            })?;

    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Oc) {
        for exposure in &runtime_exposures {
            if exposure.duration_min.unwrap_or(0.0) > 0.0
                && exposure.min_oxygen_bar + GAS_PRESSURE_TOLERANCE_BAR
                    < configuration.gas_thresholds.po2_min_bar
            {
                let gas_name = configuration
                    .gas_rack
                    .iter()
                    .find(|g| g.id == exposure.gas_id)
                    .map_or(exposure.gas_id.as_str(), |g| g.name.as_str());
                return Err(PlanError::new(format!(
                    "Open-circuit profile encounters hypoxic breathing gas '{gas_name}' (pO2 {:.3} bar < minimum limit {:.2} bar) at {:.1} m.",
                    exposure.min_oxygen_bar,
                    configuration.gas_thresholds.po2_min_bar,
                    exposure.exposure_depth_meter,
                )));
            }
        }
    }

    let mut gas_volume_plan = if matches!(configuration.rebreather_setup.mode, RebreatherMode::Oc) {
        let bottom = configuration.planner_setup.bottom_rmv_liter_per_min;
        let deco = configuration.planner_setup.deco_rmv_liter_per_min;
        match (bottom, deco) {
            (Some(bottom_rmv), Some(deco_rmv)) => Some(calculate_oc_gas_volume_plan(
                bottom_rmv,
                deco_rmv,
                &configuration.environment,
                &planned_ascent.runtime_timeline,
            )),
            (Some(bottom_rmv), None) => Some(calculate_oc_gas_volume_plan(
                bottom_rmv,
                bottom_rmv,
                &configuration.environment,
                &planned_ascent.runtime_timeline,
            )),
            (None, Some(deco_rmv)) => Some(calculate_oc_gas_volume_plan(
                deco_rmv,
                deco_rmv,
                &configuration.environment,
                &planned_ascent.runtime_timeline,
            )),
            (None, None) => None,
        }
    } else {
        None
    };

    let turn_pressure_plan = calculate_oc_turn_pressure_plan(
        configuration,
        &profile_segments,
        &planned_ascent.runtime_timeline,
        gas_volume_plan.as_ref(),
    );

    if let Some(volume_plan) = gas_volume_plan.as_mut() {
        attach_cylinder_accounting(configuration, volume_plan, turn_pressure_plan.as_ref());
    }

    let bailout_plan = bailout::calculate_deepest_point_track_from_tissues(
        configuration,
        &schedule_segments,
        initial_tissues,
    )?;

    if let Some(bailout) = &bailout_plan {
        for exposure in &bailout.runtime_exposures {
            if exposure.duration_min.unwrap_or(0.0) > 0.0
                && exposure.min_oxygen_bar + GAS_PRESSURE_TOLERANCE_BAR
                    < configuration.gas_thresholds.po2_min_bar
            {
                let gas_name = configuration
                    .gas_rack
                    .iter()
                    .find(|g| g.id == exposure.gas_id)
                    .map_or(exposure.gas_id.as_str(), |g| g.name.as_str());
                return Err(PlanError::new(format!(
                    "Open-circuit bailout ascent encounters hypoxic breathing gas '{gas_name}' (pO2 {:.3} bar < minimum limit {:.2} bar) at {:.1} m.",
                    exposure.min_oxygen_bar,
                    configuration.gas_thresholds.po2_min_bar,
                    exposure.exposure_depth_meter,
                )));
            }
        }
    }

    let mut warnings =
        vec!["Planner includes v0 runtime timeline and tissue snapshots for review.".to_string()];

    if !configuration.environment.assume_tissue_equilibration {
        warnings.push(INITIAL_TISSUE_LOADING_UNSUPPORTED_WARNING.to_string());
    }

    if is_explicit_multi_segment_profile {
        warnings.push(MULTI_SEGMENT_NDL_SCOPE_WARNING.to_string());

        if has_profile_transition_hold(&planned_ascent.runtime_timeline) {
            warnings.push(PROFILE_TRANSITION_HOLD_WARNING.to_string());
        }
    }

    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Oc)
        && has_deco_gas(configuration)
    {
        warnings.push(
            "Deco gas switches use configured switch depths and delay timing in the v0 ascent schedule."
                .to_string(),
        );
    }

    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Oc)
        && has_travel_gas(configuration)
    {
        warnings.push(
            "Travel gases are represented as eligible profile transition runtime events in v0."
                .to_string(),
        );
    }

    if planned_ascent.ascent_schedule.requires_decompression {
        warnings.push("Decompression stop schedule is a deterministic v0 estimate.".to_string());
    }

    if configuration.conservatism.gf_low != buhlmann::DEFAULT_GF_LOW
        || configuration.conservatism.gf_high != buhlmann::DEFAULT_GF_HIGH
    {
        warnings.push("Gradient factors differ from the documented 30/70 baseline.".to_string());
    }

    if let Some(warning) = ccr_shallow_diluent_fallback_warning(configuration, &runtime_exposures) {
        warnings.push(warning);
    }

    if let Some(warning) = ccr_hyperoxic_diluent_warning(configuration, &runtime_exposures) {
        warnings.push(warning);
    }

    warnings.extend(icd::ascent_transition_warnings(
        configuration,
        &planned_ascent.ascent_schedule.gas_switches,
    ));
    warnings.extend(icd::runtime_transition_warnings(
        configuration,
        &planned_ascent.runtime_timeline,
        &planned_ascent.ascent_schedule.gas_switches,
    ));

    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        if let Some(bailout_plan) = &bailout_plan {
            warnings.push(BAILOUT_MODEL_BOUNDARY_WARNING.to_string());
            if bailout_plan.gas_volume_plan.is_some() {
                warnings.push(BAILOUT_GAS_VOLUME_BOUNDARY_WARNING.to_string());
            } else {
                warnings.push(BAILOUT_GAS_VOLUME_NOT_CONFIGURED_WARNING.to_string());
            }
            warnings.extend(icd::ascent_transition_warnings(
                configuration,
                &bailout_plan.ascent_schedule.gas_switches,
            ));
        } else {
            warnings.push(BAILOUT_NOT_CONFIGURED_WARNING.to_string());
        }
    }

    if let Some(volume_plan) = &gas_volume_plan {
        for total in &volume_plan.gas_totals {
            let Some(cylinder) = &total.cylinder else {
                continue;
            };
            let gas_name = configuration
                .gas_rack
                .iter()
                .find(|gas| gas.id == total.gas_id)
                .map_or(total.gas_id.as_str(), |gas| gas.name.as_str());
            match (
                cylinder.adequacy_status,
                cylinder.ending_pressure_bar,
                cylinder.reserve_pressure_bar,
            ) {
                (Some(GasAdequacyStatus::Insufficient), Some(end_bar), _) => {
                    let display_end = if end_bar.abs() < 0.5 { 0.0 } else { end_bar };
                    warnings.push(format!(
                        "Gas '{gas_name}' exceeds configured cylinder capacity (projected end {display_end:.0} bar)."
                    ));
                }
                (Some(GasAdequacyStatus::BelowReserve), Some(end_bar), Some(reserve_bar)) => {
                    warnings.push(format!(
                        "Gas '{gas_name}' projected ending pressure ({end_bar:.0} bar) is below the configured reserve ({reserve_bar:.0} bar)."
                    ));
                }
                _ => {}
            }
        }
    }

    if no_decompression_limit_min == Some(ndl::MAX_DIRECT_ASCENT_NDL_MIN as f64) {
        warnings
            .push("No-decompression limit search reached the 720-minute search bound.".to_string());
    }

    Ok(DivePlanResult {
        status: "estimate",
        algorithm: "Buhlmann ZH-L16C",
        compartment_count: buhlmann::COMPARTMENT_COUNT,
        metric_base_units: METRIC_BASE_UNITS,
        no_decompression_limit_min,
        ascent_schedule: planned_ascent.ascent_schedule,
        runtime_timeline: planned_ascent.runtime_timeline,
        runtime_exposures,
        tissue_snapshots,
        gas_volume_plan,
        turn_pressure_plan,
        bailout_plan,
        warnings,
    })
}

/// Validates that a [`DivePlanRequest`] satisfies all physiological, mathematical, and configuration constraints.
///
/// # Errors
///
/// Returns [`PlanError`] with a descriptive message if any setting, gas, or profile segment is invalid.
pub fn validate_plan_request(request: &DivePlanRequest) -> Result<(), PlanError> {
    validate_environment(&request.configuration)?;
    validate_conservatism(&request.configuration)?;
    validate_rates(&request.configuration)?;
    validate_gas_thresholds(&request.configuration)?;
    validate_rebreather_setup(&request.configuration)?;
    validate_planner_setup(&request.configuration)?;
    validate_gas_rack(&request.configuration)?;
    validate_dive_profile(&request.dive_profile, &request.configuration)?;
    let profile_segments = normalized_profile_segments(&request.dive_profile)?;
    let deepest_profile_depth_meter = profile_segments
        .iter()
        .map(|segment| segment.target_depth_meter)
        .reduce(f64::max)
        .ok_or_else(|| PlanError::new("Dive profile requires at least one segment."))?;
    bailout::validate_setup(&request.configuration, deepest_profile_depth_meter)?;

    Ok(())
}

fn validate_environment(configuration: &GlobalSettings) -> Result<(), PlanError> {
    if !configuration.environment.elevation_meters.is_finite() {
        return Err("Elevation must be a finite number.".into());
    }

    if !is_positive_finite(configuration.environment.surface_pressure_bar) {
        return Err("Surface pressure must be greater than zero.".into());
    }

    match configuration.environment.altitude_mode {
        AltitudeMode::Manual => {}
        AltitudeMode::Elevation => {
            let expected_pressure =
                standard_surface_pressure_bar(configuration.environment.elevation_meters)?;
            if (configuration.environment.surface_pressure_bar - expected_pressure).abs()
                > ENVIRONMENT_PRESSURE_TOLERANCE_BAR
            {
                return Err(
                    "Surface pressure must match the configured elevation-derived standard-atmosphere pressure."
                        .into(),
                );
            }
        }
        AltitudeMode::Sensor => {
            return Err("Sensor-derived surface pressure is not implemented.".into());
        }
    }

    if !is_positive_finite(configuration.environment.water_density_kg_l) {
        return Err("Water density must be greater than zero.".into());
    }

    if !configuration
        .environment
        .lung_vapor_pressure_bar
        .is_finite()
        || configuration.environment.lung_vapor_pressure_bar < 0.0
    {
        return Err("Lung vapor pressure must be zero or greater.".into());
    }

    Ok(())
}

fn validate_dive_profile(
    dive_profile: &SquareDiveProfileInput,
    configuration: &GlobalSettings,
) -> Result<(), PlanError> {
    match dive_profile.segments.as_deref() {
        Some([]) => return Err("Dive profile segments must include at least one segment.".into()),
        Some(segments) => {
            for (index, segment) in segments.iter().enumerate() {
                validate_profile_segment(index, segment, configuration)?;
            }
        }
        None => {
            if !dive_profile.target_depth_meter.is_finite() || dive_profile.target_depth_meter < 0.0
            {
                return Err("Dive profile target depth must be zero or greater.".into());
            }

            if !dive_profile.bottom_time_min.is_finite() || dive_profile.bottom_time_min <= 0.0 {
                return Err("Dive profile bottom time must be greater than zero.".into());
            }

            let profile_gas = configuration
                .gas_rack
                .iter()
                .find(|gas| gas.id == dive_profile.gas_id);

            let Some(profile_gas) = profile_gas else {
                return Err("Selected dive profile gas is not present in the gas rack.".into());
            };

            validate_ccr_profile_gas(
                profile_gas,
                configuration,
                &format!("Selected dive profile gas '{}'", profile_gas.name),
            )?;
            validate_profile_gas_depth(
                dive_profile.target_depth_meter,
                profile_gas,
                &format!("Selected dive profile gas '{}'", profile_gas.name),
            )?;
        }
    }

    Ok(())
}

fn validate_profile_segment(
    index: usize,
    segment: &DiveProfileSegmentInput,
    configuration: &GlobalSettings,
) -> Result<(), PlanError> {
    let segment_number = index + 1;

    if !segment.target_depth_meter.is_finite() || segment.target_depth_meter < 0.0 {
        return Err(format!(
            "Dive profile segment {} target depth must be zero or greater.",
            segment_number
        )
        .into());
    }

    if !segment.duration_min.is_finite() || segment.duration_min <= 0.0 {
        return Err(format!(
            "Dive profile segment {} duration must be greater than zero.",
            segment_number
        )
        .into());
    }

    let segment_gas = configuration
        .gas_rack
        .iter()
        .find(|gas| gas.id == segment.gas_id);

    let Some(segment_gas) = segment_gas else {
        return Err(format!(
            "Dive profile segment {} gas is not present in the gas rack.",
            segment_number
        )
        .into());
    };

    validate_ccr_profile_gas(
        segment_gas,
        configuration,
        &format!(
            "Dive profile segment {} gas '{}'",
            segment_number, segment_gas.name
        ),
    )?;
    validate_profile_gas_depth(
        segment.target_depth_meter,
        segment_gas,
        &format!(
            "Dive profile segment {} gas '{}'",
            segment_number, segment_gas.name
        ),
    )
}

fn validate_profile_gas_depth(
    target_depth_meter: f64,
    gas: &GasRackEntry,
    gas_context: &str,
) -> Result<(), PlanError> {
    if target_depth_meter > gas.max_operating_depth_meter + GAS_DEPTH_TOLERANCE_METER {
        return Err(format!(
            "{gas_context} maximum operating depth is shallower than target depth."
        )
        .into());
    }

    Ok(())
}

fn validate_rebreather_setup(configuration: &GlobalSettings) -> Result<(), PlanError> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return Ok(());
    }

    let setpoint_bar = configuration
        .rebreather_setup
        .ccr_options
        .default_setpoint_bar;

    if !is_positive_finite(setpoint_bar) {
        return Err("CCR setpoint must be greater than zero.".into());
    }

    if setpoint_bar < configuration.gas_thresholds.po2_min_bar
        || setpoint_bar > configuration.gas_thresholds.po2_max_bar
    {
        return Err("CCR setpoint must be within configured PO2 thresholds.".into());
    }

    Ok(())
}

fn validate_planner_setup(configuration: &GlobalSettings) -> Result<(), PlanError> {
    if let Some(rmv_liter_per_min) = configuration.planner_setup.bottom_rmv_liter_per_min {
        if !is_positive_finite(rmv_liter_per_min) {
            return Err("Bottom RMV must be greater than zero when configured.".into());
        }
    }

    if let Some(rmv_liter_per_min) = configuration.planner_setup.deco_rmv_liter_per_min {
        if !is_positive_finite(rmv_liter_per_min) {
            return Err("Deco RMV must be greater than zero when configured.".into());
        }
    }

    if let Some(rmv_liter_per_min) = configuration.planner_setup.bailout_rmv_liter_per_min {
        if !is_positive_finite(rmv_liter_per_min) {
            return Err("Bailout RMV must be greater than zero when configured.".into());
        }
    }

    let turn_pressure = &configuration.planner_setup.turn_pressure;
    if !turn_pressure.reserve_floor_bar.is_finite() || turn_pressure.reserve_floor_bar < 0.0 {
        return Err("Reserve floor pressure must be zero or greater.".into());
    }

    if !is_positive_finite(turn_pressure.min_gas_rmv_multiplier) {
        return Err("Minimum Gas RMV multiplier must be greater than zero.".into());
    }

    if !turn_pressure.min_gas_problem_solving_min.is_finite()
        || turn_pressure.min_gas_problem_solving_min < 0.0
    {
        return Err("Minimum Gas problem-solving time must be zero or greater.".into());
    }

    let contingencies = &configuration.planner_setup.contingencies;
    if !is_positive_finite(contingencies.extra_time_min) {
        return Err("Contingency extra time must be greater than zero.".into());
    }

    if !is_positive_finite(contingencies.extra_depth_meter) {
        return Err("Contingency extra depth must be greater than zero.".into());
    }

    Ok(())
}

fn validate_ccr_profile_gas(
    gas: &GasRackEntry,
    configuration: &GlobalSettings,
    gas_context: &str,
) -> Result<(), PlanError> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return Ok(());
    }

    if !gas.is_diluent
        && !configuration
            .rebreather_setup
            .ccr_options
            .allow_oc_gas_as_diluent
    {
        return Err(format!("{gas_context} must be marked as a CCR diluent.").into());
    }

    if gas.f_n2 + gas.f_he <= GAS_FRACTION_TOLERANCE {
        return Err(format!(
            "{gas_context} must include a nonzero inert diluent fraction for CCR mode."
        )
        .into());
    }

    Ok(())
}

fn normalized_profile_segments(
    dive_profile: &SquareDiveProfileInput,
) -> Result<Vec<DiveProfileSegmentInput>, PlanError> {
    if let Some(segments) = &dive_profile.segments {
        if segments.is_empty() {
            return Err("Dive profile segments must include at least one segment.".into());
        }

        return Ok(segments.clone());
    }

    Ok(vec![DiveProfileSegmentInput {
        target_depth_meter: dive_profile.target_depth_meter,
        duration_min: dive_profile.bottom_time_min,
        gas_id: dive_profile.gas_id.clone(),
    }])
}

fn validate_conservatism(configuration: &GlobalSettings) -> Result<(), PlanError> {
    let gf_low = configuration.conservatism.gf_low;
    let gf_high = configuration.conservatism.gf_high;

    if !is_valid_fraction(gf_low) || !is_valid_fraction(gf_high) {
        return Err("Gradient factors must be between 0.0 and 1.0.".into());
    }

    if gf_low > gf_high {
        return Err("Gradient factor low must be less than or equal to high.".into());
    }

    Ok(())
}

fn validate_gas_rack(configuration: &GlobalSettings) -> Result<(), PlanError> {
    if configuration.gas_rack.is_empty() {
        return Err("At least one gas must be configured.".into());
    }

    let mut seen_gas_ids = Vec::<&str>::new();

    for (index, gas) in configuration.gas_rack.iter().enumerate() {
        if gas.id.trim().is_empty() {
            return Err(format!("Gas {} must have an id.", index + 1).into());
        }

        if seen_gas_ids.contains(&gas.id.as_str()) {
            return Err(format!("Gas id '{}' must be unique.", gas.id).into());
        }

        seen_gas_ids.push(gas.id.as_str());

        if gas.name.trim().is_empty() {
            return Err(format!("Gas '{}' must have a name.", gas.id).into());
        }

        if !is_valid_fraction(gas.f_o2)
            || !is_valid_fraction(gas.f_he)
            || !is_valid_fraction(gas.f_n2)
        {
            return Err(
                format!("Gas '{}' fractions must be between 0.0 and 1.0.", gas.name).into(),
            );
        }

        let fraction_sum = gas.f_o2 + gas.f_he + gas.f_n2;

        if (fraction_sum - 1.0).abs() > GAS_FRACTION_TOLERANCE {
            return Err(format!("Gas '{}' fractions must sum to 1.0.", gas.name).into());
        }

        if !gas.switch_depth_meter.is_finite() || gas.switch_depth_meter < 0.0 {
            return Err(format!("Gas '{}' switch depth must be zero or greater.", gas.name).into());
        }

        if !gas.max_operating_depth_meter.is_finite() || gas.max_operating_depth_meter < 0.0 {
            return Err(format!(
                "Gas '{}' maximum operating depth must be zero or greater.",
                gas.name
            )
            .into());
        }

        let (po2_mod_limit_bar, po2_mod_limit_label) = match gas.usage_type {
            GasUsageType::Deco => (
                configuration.gas_thresholds.deco_gas_po2_mod_bar,
                "deco gas",
            ),
            GasUsageType::Bottom | GasUsageType::Travel => (
                configuration.gas_thresholds.bottom_gas_po2_mod_bar,
                "bottom/travel gas",
            ),
        };
        let gas_mod_po2 = gas_po2_at_depth_bar(
            gas.max_operating_depth_meter,
            &configuration.environment,
            gas,
        );
        if gas_mod_po2 > po2_mod_limit_bar + GAS_PRESSURE_TOLERANCE_BAR {
            return Err(format!(
                "Gas '{}' maximum operating depth exceeds configured {po2_mod_limit_label} pO2 MOD limit.",
                gas.name,
            )
            .into());
        }

        if matches!(gas.usage_type, GasUsageType::Deco | GasUsageType::Travel)
            && gas.switch_depth_meter > gas.max_operating_depth_meter + GAS_DEPTH_TOLERANCE_METER
        {
            return Err(format!(
                "Gas '{}' switch depth must not exceed maximum operating depth.",
                gas.name
            )
            .into());
        }

        if let Some(tank_volume_liter) = gas.tank_volume_liter {
            if !is_positive_finite(tank_volume_liter) {
                return Err(format!(
                    "Gas '{}' tank volume must be greater than zero when configured.",
                    gas.name
                )
                .into());
            }
        }

        if let Some(start_pressure_bar) = gas.start_pressure_bar {
            if !is_positive_finite(start_pressure_bar) {
                return Err(format!(
                    "Gas '{}' starting pressure must be greater than zero when configured.",
                    gas.name
                )
                .into());
            }
        }
    }

    Ok(())
}

fn validate_gas_thresholds(configuration: &GlobalSettings) -> Result<(), PlanError> {
    let gas_thresholds = &configuration.gas_thresholds;

    if !is_positive_finite(gas_thresholds.bottom_gas_po2_mod_bar) {
        return Err("Bottom/travel gas pO2 MOD limit must be greater than zero.".into());
    }

    if !is_positive_finite(gas_thresholds.deco_gas_po2_mod_bar) {
        return Err("Deco gas pO2 MOD limit must be greater than zero.".into());
    }

    if !is_positive_finite(gas_thresholds.po2_min_bar)
        || !is_positive_finite(gas_thresholds.po2_max_bar)
        || gas_thresholds.po2_min_bar > gas_thresholds.po2_max_bar
    {
        return Err("PO2 thresholds must be positive and ordered.".into());
    }

    if !is_positive_finite(gas_thresholds.pn2_max_bar) {
        return Err("PN2 threshold must be greater than zero.".into());
    }

    if !is_positive_finite(gas_thresholds.phe_max_bar) {
        return Err("PHe threshold must be greater than zero.".into());
    }

    Ok(())
}

fn validate_rates(configuration: &GlobalSettings) -> Result<(), PlanError> {
    if !is_positive_finite(configuration.rates.descent_meter_per_min) {
        return Err("Descent rate must be greater than zero.".into());
    }

    if !is_positive_finite(
        configuration
            .rates
            .ascent_profile
            .bottom_to_first_stop_meter_per_min,
    ) {
        return Err("Direct ascent rate must be greater than zero.".into());
    }

    if !is_positive_finite(
        configuration
            .rates
            .ascent_profile
            .between_stops_meter_per_min,
    ) {
        return Err("Between-stops ascent rate must be greater than zero.".into());
    }

    if !is_positive_finite(
        configuration
            .rates
            .ascent_profile
            .last_stop_to_surface_meter_per_min,
    ) {
        return Err("Last-stop ascent rate must be greater than zero.".into());
    }

    if !is_positive_finite(configuration.rates.stop_interval_meter) {
        return Err("Stop interval must be greater than zero.".into());
    }

    if !configuration.rates.last_stop_depth_meter.is_finite()
        || configuration.rates.last_stop_depth_meter < 0.0
    {
        return Err("Last stop depth must be zero or greater.".into());
    }

    Ok(())
}

fn is_valid_fraction(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn is_positive_finite(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn has_deco_gas(configuration: &GlobalSettings) -> bool {
    configuration
        .gas_rack
        .iter()
        .any(|gas| matches!(gas.usage_type, GasUsageType::Deco))
}

fn has_travel_gas(configuration: &GlobalSettings) -> bool {
    configuration
        .gas_rack
        .iter()
        .any(|gas| matches!(gas.usage_type, GasUsageType::Travel))
}

fn has_profile_transition_hold(runtime_timeline: &[RuntimeEvent]) -> bool {
    runtime_timeline
        .iter()
        .enumerate()
        .any(|(event_index, event)| {
            matches!(event, RuntimeEvent::DecoStopHold { .. })
                && runtime_timeline[event_index + 1..]
                    .iter()
                    .any(|later_event| {
                        matches!(later_event, RuntimeEvent::ProfileTransition { .. })
                    })
        })
}

fn ccr_hyperoxic_diluent_warning(
    configuration: &GlobalSettings,
    exposures: &[runtime::RuntimeExposure],
) -> Option<String> {
    let intercepted_count = exposures
        .iter()
        .filter(|exposure| exposure.hyperoxic_diluent_intercepted)
        .count();
    let maximum = exposures
        .iter()
        .filter(|exposure| exposure.hyperoxic_diluent_intercepted)
        .max_by(|left, right| left.oxygen_bar.total_cmp(&right.oxygen_bar))?;
    let gas_name = configuration
        .gas_rack
        .iter()
        .find(|gas| gas.id == maximum.gas_id)
        .map_or(maximum.gas_id.as_str(), |gas| gas.name.as_str());

    Some(format!(
        "CCR hyperoxic diluent interceptor was active in {intercepted_count} runtime event{}; {gas_name} diluent raised modeled loop pO2 from {:.3} bar to {:.3} bar at {:.1} m.",
        if intercepted_count == 1 { "" } else { "s" },
        maximum.configured_setpoint_bar?,
        maximum.oxygen_bar,
        maximum.exposure_depth_meter,
    ))
}

fn ccr_shallow_diluent_fallback_warning(
    configuration: &GlobalSettings,
    exposures: &[runtime::RuntimeExposure],
) -> Option<String> {
    let fallback_count = exposures
        .iter()
        .filter(|exposure| exposure.shallow_diluent_fallback_active)
        .count();
    let (exposure, minimum) = exposures
        .iter()
        .flat_map(|exposure| {
            exposure
                .setpoint_profile
                .iter()
                .map(move |point| (exposure, point))
        })
        .filter(|(_, point)| point.shallow_diluent_fallback_active)
        .min_by(|(_, left), (_, right)| left.oxygen_bar.total_cmp(&right.oxygen_bar))?;
    let gas_name = configuration
        .gas_rack
        .iter()
        .find(|gas| gas.id == exposure.gas_id)
        .map_or(exposure.gas_id.as_str(), |gas| gas.name.as_str());

    Some(format!(
        "CCR shallow-water diluent fallback was active in {fallback_count} runtime event{}; {gas_name} used raw diluent pO2 {:.3} bar at {:.1} m because ambient pressure was below the configured {:.3} bar setpoint.",
        if fallback_count == 1 { "" } else { "s" },
        minimum.oxygen_bar,
        minimum.depth_meter,
        exposure.configured_setpoint_bar?,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::algorithm::buhlmann;
    use super::super::settings::*;
    use super::super::test_support::{
        default_configuration, ean32_travel_gas, ean50_bailout_gas, ean50_deco_gas,
        oxygen_deco_gas, trimix_12_65_bottom_gas, trimix_18_45_bailout_gas,
    };
    use super::*;

    fn default_request() -> DivePlanRequest {
        DivePlanRequest {
            configuration: default_configuration(),
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 30.0,
                bottom_time_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
                segments: None,
            },
        }
    }

    fn ccr_bailout_request() -> DivePlanRequest {
        let mut request = default_request();
        request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        request.configuration.gas_rack[0] = trimix_12_65_bottom_gas();
        request
            .configuration
            .gas_rack
            .extend([trimix_18_45_bailout_gas(), ean50_bailout_gas()]);
        request.dive_profile.target_depth_meter = 60.0;
        request.dive_profile.bottom_time_min = 30.0;
        request
    }

    fn expect_plan_error(request: DivePlanRequest, expected_error: &str) {
        let error = calculate_plan(request).expect_err("planner should reject request");

        assert_eq!(error, expected_error);
    }

    #[test]
    fn returns_estimate_and_ascent_schedule_for_default_configuration() {
        let result = calculate_plan(default_request()).expect("planner should return result");

        assert_eq!(result.status, "estimate");
        assert_eq!(result.algorithm, "Buhlmann ZH-L16C");
        assert_eq!(result.compartment_count, buhlmann::COMPARTMENT_COUNT);
        assert_eq!(result.metric_base_units.depth, "meters");
        assert_eq!(result.metric_base_units.pressure, "bar");
        assert_eq!(result.metric_base_units.volume, "liters");
        assert_eq!(result.metric_base_units.temperature, "celsius");
        assert_eq!(result.metric_base_units.time, "minutes");
        let no_decompression_limit_min = result
            .no_decompression_limit_min
            .expect("planner should return an NDL estimate");
        assert!(no_decompression_limit_min > 0.0);
        assert!(result.ascent_schedule.requires_decompression);
        assert!(!result.ascent_schedule.decompression_stops.is_empty());
        assert!(result.ascent_schedule.total_decompression_stop_time_min > 0);
        assert_eq!(result.ascent_schedule.final_depth_meter, 0.0);
        assert!(matches!(
            result.runtime_timeline.first(),
            Some(RuntimeEvent::Descent { .. })
        ));
        assert!(result
            .runtime_timeline
            .iter()
            .any(|event| matches!(event, RuntimeEvent::DecoStopHold { .. })));
        assert!(result
            .runtime_timeline
            .iter()
            .any(|event| matches!(event, RuntimeEvent::Ascent { .. })));
        assert_eq!(
            result.tissue_snapshots.len(),
            result.runtime_timeline.len() + 1
        );
        assert_eq!(
            result.runtime_exposures.len(),
            result.runtime_timeline.len()
        );
        assert!(result
            .runtime_exposures
            .iter()
            .all(|exposure| exposure.mode == RebreatherMode::Oc));
        assert_eq!(result.tissue_snapshots[0].runtime_min, 0.0);
        assert_eq!(result.tissue_snapshots[0].depth_meter, 0.0);
        assert_eq!(result.tissue_snapshots[0].event_index, None);
        assert_eq!(result.tissue_snapshots[0].event_kind, None);
        assert_eq!(
            result.tissue_snapshots[0].compartments.len(),
            buhlmann::COMPARTMENT_COUNT
        );
        assert!(result.tissue_snapshots.iter().all(|snapshot| {
            snapshot.leading_compartment_number >= 1
                && snapshot.leading_compartment_number <= buhlmann::COMPARTMENT_COUNT
                && snapshot.compartments.len() == buhlmann::COMPARTMENT_COUNT
        }));
        assert_eq!(result.tissue_snapshots[1].event_index, Some(0));
        assert_eq!(
            result.tissue_snapshots[1].event_kind,
            Some(result.runtime_timeline[0].kind())
        );
        let serialized_result =
            serde_json::to_value(&result).expect("planner result should serialize");
        assert!(serialized_result["tissueSnapshots"].is_array());
        assert_eq!(
            serialized_result["tissueSnapshots"][0]["compartments"][0]["compartmentNumber"],
            1
        );
        assert_eq!(
            result.warnings,
            vec![
                "Planner includes v0 runtime timeline and tissue snapshots for review.".to_string(),
                "Decompression stop schedule is a deterministic v0 estimate.".to_string(),
            ]
        );
    }

    #[test]
    fn calculates_explicit_multi_segment_profile() {
        let mut request = default_request();
        request.dive_profile.segments = Some(vec![
            DiveProfileSegmentInput {
                target_depth_meter: 30.0,
                duration_min: 10.0,
                gas_id: "cyl_default_01".to_string(),
            },
            DiveProfileSegmentInput {
                target_depth_meter: 18.0,
                duration_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
            },
        ]);

        let result = calculate_plan(request).expect("planner should return result");

        assert_eq!(result.status, "estimate");
        assert_eq!(result.ascent_schedule.final_depth_meter, 0.0);
        let no_decompression_limit_min = result
            .no_decompression_limit_min
            .expect("multi-segment profile should return a remaining NDL");
        assert!(no_decompression_limit_min >= 0.0);
        assert!(result
            .runtime_timeline
            .iter()
            .any(|event| matches!(event, RuntimeEvent::ProfileTransition { .. })));
        assert!(result
            .warnings
            .contains(&MULTI_SEGMENT_NDL_SCOPE_WARNING.to_string()));
        assert!(!result
            .warnings
            .contains(&PROFILE_TRANSITION_HOLD_WARNING.to_string()));
    }

    #[test]
    fn calculates_single_explicit_segment_profile_with_square_ndl() {
        let mut request = default_request();
        request.dive_profile.segments = Some(vec![DiveProfileSegmentInput {
            target_depth_meter: 30.0,
            duration_min: 20.0,
            gas_id: "cyl_default_01".to_string(),
        }]);

        let result = calculate_plan(request).expect("planner should return result");

        assert!(result.no_decompression_limit_min.is_some());
        assert!(!result
            .warnings
            .contains(&MULTI_SEGMENT_NDL_SCOPE_WARNING.to_string()));
    }

    #[test]
    fn warns_when_deco_gases_are_available_for_switching() {
        let mut request = default_request();
        request.configuration.gas_rack.push(ean50_deco_gas());

        let result = calculate_plan(request).expect("planner should return result");

        assert!(result.warnings.contains(
            &"Deco gas switches use configured switch depths and delay timing in the v0 ascent schedule."
                .to_string()
        ));
    }

    #[test]
    fn accepts_pure_oxygen_at_six_meter_mod_with_one_point_six_po2_limit() {
        let mut request = default_request();
        request.configuration.gas_rack.push(oxygen_deco_gas());

        let result = calculate_plan(request).expect("planner should accept oxygen at 6m MOD");

        assert!(result.warnings.contains(
            &"Deco gas switches use configured switch depths and delay timing in the v0 ascent schedule."
                .to_string()
        ));
    }

    #[test]
    fn warns_when_travel_gases_are_available_for_profile_transitions() {
        let mut request = default_request();
        request.configuration.gas_rack.push(ean32_travel_gas());

        let result = calculate_plan(request).expect("planner should return result");

        assert!(result.warnings.contains(
            &"Travel gases are represented as eligible profile transition runtime events in v0."
                .to_string()
        ));
    }

    #[test]
    fn warns_when_gradient_factors_differ_from_baseline() {
        let mut request = default_request();
        request.configuration.conservatism.gf_high = 0.85;

        let result = calculate_plan(request).expect("planner should return result");

        assert!(result
            .warnings
            .contains(&"Gradient factors differ from the documented 30/70 baseline.".to_string()));
    }

    #[test]
    fn icd_transition_screen_is_warning_only_and_respects_setting() {
        let mut request = default_request();
        request.configuration.gas_rack[0] = trimix_12_65_bottom_gas();
        request.configuration.gas_rack.push(ean32_travel_gas());
        request.configuration.gas_rack.push(ean50_deco_gas());
        request.dive_profile.target_depth_meter = 60.0;
        request.dive_profile.bottom_time_min = 30.0;

        let enabled_result =
            calculate_plan(request.clone()).expect("trimix plan should be calculated");
        assert!(enabled_result
            .warnings
            .iter()
            .any(|warning| warning.contains("Potential ICD gas transition")
                && warning.contains("Tx12/65 to EAN32 Travel")));

        request
            .configuration
            .planner_setup
            .show_warnings_for_isobaric_counterdiffusion = false;
        let disabled_result = calculate_plan(request).expect("trimix plan should be calculated");

        assert!(!disabled_result
            .warnings
            .iter()
            .any(|warning| warning.contains("Potential ICD gas transition")));
        assert_eq!(
            enabled_result.ascent_schedule,
            disabled_result.ascent_schedule
        );
        assert_eq!(
            enabled_result.runtime_timeline,
            disabled_result.runtime_timeline
        );
        assert_eq!(
            enabled_result.runtime_exposures,
            disabled_result.runtime_exposures
        );
        assert_eq!(
            enabled_result.tissue_snapshots,
            disabled_result.tissue_snapshots
        );
    }

    #[test]
    fn open_circuit_hypoxic_profile_without_travel_gas_is_hard_rejected() {
        let mut request = default_request();
        request.configuration.gas_rack[0] = trimix_12_65_bottom_gas();
        request.dive_profile.target_depth_meter = 60.0;
        request.dive_profile.bottom_time_min = 30.0;

        let error = calculate_plan(request).expect_err("planner should reject hypoxic OC profile");
        assert!(error
            .to_string()
            .contains("Open-circuit profile encounters hypoxic breathing gas 'Tx12/65'"));
    }

    #[test]
    fn ccr_mode_uses_setpoint_model_without_unsupported_warning() {
        let mut request = default_request();
        request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        request
            .configuration
            .rebreather_setup
            .ccr_options
            .default_setpoint_bar = 1.1;

        let result = calculate_plan(request).expect("planner should return result");

        assert!(!result
            .warnings
            .iter()
            .any(|warning| warning.contains("CCR") && warning.contains("not implemented")));
        assert_eq!(
            result.runtime_exposures.len(),
            result.runtime_timeline.len()
        );
        assert!(result
            .runtime_exposures
            .iter()
            .all(|exposure| exposure.mode == RebreatherMode::Ccr
                && exposure.setpoint_bar == Some(1.1)
                && exposure.oxygen_bar == 1.1));
        assert!(result
            .runtime_exposures
            .iter()
            .any(|exposure| exposure.nitrogen_bar < exposure.inspired_pressure_bar * 0.79));
        assert!(result.bailout_plan.is_none());
        assert!(result
            .warnings
            .contains(&BAILOUT_NOT_CONFIGURED_WARNING.to_string()));
    }

    #[test]
    fn ccr_hyperoxic_diluent_floor_updates_runtime_output_and_warning() {
        let mut request = default_request();
        request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        request.dive_profile.target_depth_meter = 45.0;
        request.dive_profile.bottom_time_min = 30.0;

        let result = calculate_plan(request).expect("planner should return result");
        let intercepted = result
            .runtime_exposures
            .iter()
            .filter(|exposure| exposure.hyperoxic_diluent_intercepted)
            .collect::<Vec<_>>();

        assert!(!intercepted.is_empty());
        assert!(intercepted.iter().all(|exposure| {
            exposure.configured_setpoint_bar == Some(1.1)
                && exposure.diluent_oxygen_bar == Some(exposure.oxygen_bar)
                && exposure.setpoint_bar == Some(exposure.oxygen_bar)
                && exposure.oxygen_bar > 1.1
        }));
        assert!(result.warnings.iter().any(|warning| {
            warning.contains("CCR hyperoxic diluent interceptor")
                && warning.contains("Air diluent")
                && warning.contains("45.0 m")
        }));
    }

    #[test]
    fn ccr_shallow_water_fallback_updates_runtime_output_and_warning() {
        let mut request = default_request();
        request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;

        let result = calculate_plan(request).expect("planner should return result");
        let fallback_exposures = result
            .runtime_exposures
            .iter()
            .filter(|exposure| exposure.shallow_diluent_fallback_active)
            .collect::<Vec<_>>();

        assert!(!fallback_exposures.is_empty());
        assert!(fallback_exposures.iter().any(|exposure| {
            exposure.setpoint_profile.iter().any(|point| {
                point.shallow_diluent_fallback_active
                    && point.depth_meter == 0.0
                    && point.oxygen_bar < 1.1
            })
        }));
        assert!(result.warnings.iter().any(|warning| {
            warning.contains("CCR shallow-water diluent fallback")
                && warning.contains("Air")
                && warning.contains("0.0 m")
                && warning.contains("1.100 bar setpoint")
        }));
    }

    #[test]
    fn oc_runtime_does_not_apply_the_ccr_diluent_floor() {
        let mut request = default_request();
        request.dive_profile.target_depth_meter = 45.0;

        let result = calculate_plan(request).expect("planner should return result");

        assert!(result.runtime_exposures.iter().all(|exposure| {
            exposure.setpoint_bar.is_none()
                && exposure.configured_setpoint_bar.is_none()
                && exposure.diluent_oxygen_bar.is_none()
                && !exposure.shallow_diluent_fallback_active
                && !exposure.hyperoxic_diluent_intercepted
        }));
        assert!(!result
            .warnings
            .iter()
            .any(|warning| warning.contains("hyperoxic diluent interceptor")));
        assert!(!result
            .warnings
            .iter()
            .any(|warning| warning.contains("shallow-water diluent fallback")));
    }

    #[test]
    fn ccr_bailout_track_forks_at_depth_and_uses_oc_gases() {
        let result = calculate_plan(ccr_bailout_request()).expect("CCR bailout plan");
        let bailout = result.bailout_plan.as_ref().expect("bailout track");

        assert_eq!(bailout.trigger_depth_meter, 60.0);
        assert_eq!(bailout.trigger_runtime_min, 30.0);
        assert_eq!(bailout.trigger_diluent_gas_id, "cyl_default_01");
        assert_eq!(bailout.initial_bailout_gas_id, "bailout_tx18_45");
        assert!(bailout.ascent_schedule.requires_decompression);
        assert!(bailout
            .ascent_schedule
            .gas_switches
            .iter()
            .any(|gas_switch| gas_switch.to_gas_id == "bailout_ean50"));
        assert!(
            bailout
                .runtime_exposures
                .iter()
                .all(|exposure| exposure.mode == RebreatherMode::Oc
                    && exposure.setpoint_bar.is_none())
        );
        assert!(result
            .runtime_exposures
            .iter()
            .all(|exposure| exposure.mode == RebreatherMode::Ccr));
        assert!(result
            .warnings
            .contains(&BAILOUT_MODEL_BOUNDARY_WARNING.to_string()));
        assert!(result
            .warnings
            .contains(&BAILOUT_GAS_VOLUME_NOT_CONFIGURED_WARNING.to_string()));
        assert!(bailout.gas_volume_plan.is_none());

        let trigger_snapshot = result
            .tissue_snapshots
            .iter()
            .find(|snapshot| {
                (snapshot.runtime_min - bailout.trigger_runtime_min).abs() <= f64::EPSILON
                    && (snapshot.depth_meter - bailout.trigger_depth_meter).abs() <= f64::EPSILON
            })
            .expect("primary trigger tissue snapshot");
        assert_eq!(
            bailout.tissue_snapshots[0].compartments,
            trigger_snapshot.compartments
        );
        assert_eq!(
            bailout.tissue_snapshots[0].runtime_min,
            bailout.trigger_runtime_min
        );
    }

    #[test]
    fn ccr_bailout_track_calculates_surface_volume_by_gas_when_rmv_is_configured() {
        let mut request = ccr_bailout_request();
        request
            .configuration
            .planner_setup
            .bailout_rmv_liter_per_min = Some(40.0);

        let result = calculate_plan(request).expect("CCR bailout volume plan");
        let bailout = result.bailout_plan.as_ref().expect("bailout track");
        let volume = bailout.gas_volume_plan.as_ref().expect("gas volume plan");

        assert_eq!(volume.rmv_liter_per_min, 40.0);
        assert!(!volume.event_consumption.is_empty());
        assert!(volume.gas_totals.len() >= 2);
        assert!(volume.total_surface_volume_liter > 0.0);
        assert!(volume
            .event_consumption
            .iter()
            .all(|event| event.duration_min > 0.0
                && event.average_ambient_pressure_bar > 0.0
                && event.surface_volume_liter > 0.0));
        assert!(result
            .warnings
            .contains(&BAILOUT_GAS_VOLUME_BOUNDARY_WARNING.to_string()));
        assert!(!result
            .warnings
            .contains(&BAILOUT_GAS_VOLUME_NOT_CONFIGURED_WARNING.to_string()));
    }

    #[test]
    fn designated_ccr_bailout_requires_a_depth_capable_bottom_gas() {
        let mut request = default_request();
        request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        request.configuration.gas_rack.push(ean50_bailout_gas());

        expect_plan_error(
            request,
            "CCR bailout track requires a designated bottom bailout gas with an MOD of at least 30.0 m.",
        );
    }

    #[test]
    fn oc_mode_ignores_bailout_designations() {
        let mut request = default_request();
        request.configuration.gas_rack[0].is_bailout = true;

        let result = calculate_plan(request).expect("OC plan");

        assert!(result.bailout_plan.is_none());
        assert!(!result
            .warnings
            .iter()
            .any(|warning| warning.contains("bailout track")));
    }

    #[test]
    fn warns_when_initial_tissue_equilibration_is_disabled_without_initial_loading_model() {
        let baseline_result =
            calculate_plan(default_request()).expect("planner should return baseline result");
        let mut request = default_request();
        request
            .configuration
            .environment
            .assume_tissue_equilibration = false;

        let result = calculate_plan(request).expect("planner should return result");

        assert!(result
            .warnings
            .contains(&INITIAL_TISSUE_LOADING_UNSUPPORTED_WARNING.to_string()));
        assert_eq!(
            result.no_decompression_limit_min,
            baseline_result.no_decompression_limit_min
        );
        assert_eq!(result.ascent_schedule, baseline_result.ascent_schedule);
        assert_eq!(result.tissue_snapshots, baseline_result.tissue_snapshots);
    }

    #[test]
    fn rejects_unsupported_breathing_mode_on_deserialization() {
        let mut request_value =
            serde_json::to_value(default_request()).expect("request should serialize");
        request_value["configuration"]["rebreatherSetup"]["mode"] =
            serde_json::Value::String("unsupported-mode".to_string());

        let parsed_request = serde_json::from_value::<DivePlanRequest>(request_value);

        assert!(parsed_request.is_err());
    }

    #[test]
    fn rejects_invalid_environment_settings() {
        let mut surface_pressure_request = default_request();
        surface_pressure_request
            .configuration
            .environment
            .surface_pressure_bar = 0.0;

        expect_plan_error(
            surface_pressure_request,
            "Surface pressure must be greater than zero.",
        );

        let mut water_density_request = default_request();
        water_density_request
            .configuration
            .environment
            .water_density_kg_l = 0.0;

        expect_plan_error(
            water_density_request,
            "Water density must be greater than zero.",
        );

        let mut lung_vapor_request = default_request();
        lung_vapor_request
            .configuration
            .environment
            .lung_vapor_pressure_bar = -0.1;

        expect_plan_error(
            lung_vapor_request,
            "Lung vapor pressure must be zero or greater.",
        );

        let mut non_finite_elevation_request = default_request();
        non_finite_elevation_request
            .configuration
            .environment
            .elevation_meters = f64::NAN;
        expect_plan_error(
            non_finite_elevation_request,
            "Elevation must be a finite number.",
        );

        let mut sensor_request = default_request();
        sensor_request.configuration.environment.altitude_mode = AltitudeMode::Sensor;
        expect_plan_error(
            sensor_request,
            "Sensor-derived surface pressure is not implemented.",
        );
    }

    #[test]
    fn elevation_mode_requires_matching_standard_atmosphere_pressure() {
        let mut request = default_request();
        request.configuration.environment.altitude_mode = AltitudeMode::Elevation;
        request.configuration.environment.elevation_meters = 1_000.0;
        request.configuration.environment.surface_pressure_bar =
            standard_surface_pressure_bar(1_000.0).unwrap();

        assert!(calculate_plan(request.clone()).is_ok());

        request.configuration.environment.surface_pressure_bar = 1.013_25;
        expect_plan_error(
            request,
            "Surface pressure must match the configured elevation-derived standard-atmosphere pressure.",
        );
    }

    #[test]
    fn rejects_missing_selected_profile_gas() {
        let mut request = default_request();
        request.dive_profile.gas_id = "missing_gas".to_string();

        expect_plan_error(
            request,
            "Selected dive profile gas is not present in the gas rack.",
        );
    }

    #[test]
    fn rejects_square_profile_gas_deeper_than_configured_mod() {
        let mut request = default_request();
        request.dive_profile.target_depth_meter = 57.0;

        expect_plan_error(
            request,
            "Selected dive profile gas 'Air' maximum operating depth is shallower than target depth.",
        );
    }

    #[test]
    fn rejects_empty_explicit_profile_segments() {
        let mut request = default_request();
        request.dive_profile.segments = Some(Vec::new());

        expect_plan_error(
            request,
            "Dive profile segments must include at least one segment.",
        );
    }

    #[test]
    fn rejects_invalid_explicit_profile_segment() {
        let mut request = default_request();
        request.dive_profile.segments = Some(vec![DiveProfileSegmentInput {
            target_depth_meter: 30.0,
            duration_min: 20.0,
            gas_id: "missing_gas".to_string(),
        }]);

        expect_plan_error(
            request,
            "Dive profile segment 1 gas is not present in the gas rack.",
        );
    }

    #[test]
    fn rejects_explicit_profile_segment_gas_deeper_than_configured_mod() {
        let mut request = default_request();
        request.configuration.gas_rack.push(ean50_deco_gas());
        request.dive_profile.segments = Some(vec![DiveProfileSegmentInput {
            target_depth_meter: 24.0,
            duration_min: 20.0,
            gas_id: "ean50_deco".to_string(),
        }]);

        expect_plan_error(
            request,
            "Dive profile segment 1 gas 'EAN50 Deco' maximum operating depth is shallower than target depth.",
        );
    }

    #[test]
    fn rejects_non_positive_bottom_time() {
        let mut zero_time_request = default_request();
        zero_time_request.dive_profile.bottom_time_min = 0.0;

        expect_plan_error(
            zero_time_request,
            "Dive profile bottom time must be greater than zero.",
        );

        let mut negative_time_request = default_request();
        negative_time_request.dive_profile.bottom_time_min = -1.0;

        expect_plan_error(
            negative_time_request,
            "Dive profile bottom time must be greater than zero.",
        );
    }

    #[test]
    fn rejects_negative_target_depth() {
        let mut request = default_request();
        request.dive_profile.target_depth_meter = -1.0;

        expect_plan_error(
            request,
            "Dive profile target depth must be zero or greater.",
        );
    }

    #[test]
    fn rejects_gradient_factors_outside_supported_range() {
        let mut request = default_request();
        request.configuration.conservatism.gf_low = -0.1;

        expect_plan_error(request, "Gradient factors must be between 0.0 and 1.0.");
    }

    #[test]
    fn rejects_gradient_factor_low_above_high() {
        let mut request = default_request();
        request.configuration.conservatism.gf_low = 0.8;
        request.configuration.conservatism.gf_high = 0.7;

        expect_plan_error(
            request,
            "Gradient factor low must be less than or equal to high.",
        );
    }

    #[test]
    fn rejects_non_positive_rates_used_by_direct_ascent_estimator() {
        let mut descent_rate_request = default_request();
        descent_rate_request
            .configuration
            .rates
            .descent_meter_per_min = 0.0;

        expect_plan_error(
            descent_rate_request,
            "Descent rate must be greater than zero.",
        );

        let mut ascent_rate_request = default_request();
        ascent_rate_request
            .configuration
            .rates
            .ascent_profile
            .bottom_to_first_stop_meter_per_min = 0.0;

        expect_plan_error(
            ascent_rate_request,
            "Direct ascent rate must be greater than zero.",
        );

        let mut between_stop_rate_request = default_request();
        between_stop_rate_request
            .configuration
            .rates
            .ascent_profile
            .between_stops_meter_per_min = 0.0;

        expect_plan_error(
            between_stop_rate_request,
            "Between-stops ascent rate must be greater than zero.",
        );

        let mut last_stop_rate_request = default_request();
        last_stop_rate_request
            .configuration
            .rates
            .ascent_profile
            .last_stop_to_surface_meter_per_min = 0.0;

        expect_plan_error(
            last_stop_rate_request,
            "Last-stop ascent rate must be greater than zero.",
        );

        let mut stop_interval_request = default_request();
        stop_interval_request
            .configuration
            .rates
            .stop_interval_meter = 0.0;

        expect_plan_error(
            stop_interval_request,
            "Stop interval must be greater than zero.",
        );

        let mut last_stop_depth_request = default_request();
        last_stop_depth_request
            .configuration
            .rates
            .last_stop_depth_meter = -1.0;

        expect_plan_error(
            last_stop_depth_request,
            "Last stop depth must be zero or greater.",
        );
    }

    #[test]
    fn rejects_invalid_gas_thresholds() {
        let mut bottom_po2_mod_request = default_request();
        bottom_po2_mod_request
            .configuration
            .gas_thresholds
            .bottom_gas_po2_mod_bar = 0.0;

        expect_plan_error(
            bottom_po2_mod_request,
            "Bottom/travel gas pO2 MOD limit must be greater than zero.",
        );

        let mut deco_po2_mod_request = default_request();
        deco_po2_mod_request
            .configuration
            .gas_thresholds
            .deco_gas_po2_mod_bar = 0.0;

        expect_plan_error(
            deco_po2_mod_request,
            "Deco gas pO2 MOD limit must be greater than zero.",
        );

        let mut po2_threshold_request = default_request();
        po2_threshold_request
            .configuration
            .gas_thresholds
            .po2_min_bar = 1.7;
        po2_threshold_request
            .configuration
            .gas_thresholds
            .po2_max_bar = 1.6;

        expect_plan_error(
            po2_threshold_request,
            "PO2 thresholds must be positive and ordered.",
        );

        let mut pn2_threshold_request = default_request();
        pn2_threshold_request
            .configuration
            .gas_thresholds
            .pn2_max_bar = 0.0;

        expect_plan_error(
            pn2_threshold_request,
            "PN2 threshold must be greater than zero.",
        );

        let mut phe_threshold_request = default_request();
        phe_threshold_request
            .configuration
            .gas_thresholds
            .phe_max_bar = 0.0;

        expect_plan_error(
            phe_threshold_request,
            "PHe threshold must be greater than zero.",
        );
    }

    #[test]
    fn rejects_invalid_ccr_setpoints() {
        let mut low_request = default_request();
        low_request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        low_request
            .configuration
            .rebreather_setup
            .ccr_options
            .default_setpoint_bar = 0.0;

        expect_plan_error(low_request, "CCR setpoint must be greater than zero.");

        let mut high_request = default_request();
        high_request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        high_request
            .configuration
            .rebreather_setup
            .ccr_options
            .default_setpoint_bar = 1.7;

        expect_plan_error(
            high_request,
            "CCR setpoint must be within configured PO2 thresholds.",
        );
    }

    #[test]
    fn rejects_invalid_configured_bailout_rmv() {
        let mut request = default_request();
        request
            .configuration
            .planner_setup
            .bailout_rmv_liter_per_min = Some(0.0);

        expect_plan_error(
            request,
            "Bailout RMV must be greater than zero when configured.",
        );
    }

    #[test]
    fn rejects_invalid_configured_oc_rmv_values() {
        let mut bottom_request = default_request();
        bottom_request
            .configuration
            .planner_setup
            .bottom_rmv_liter_per_min = Some(0.0);
        expect_plan_error(
            bottom_request,
            "Bottom RMV must be greater than zero when configured.",
        );

        let mut deco_request = default_request();
        deco_request
            .configuration
            .planner_setup
            .deco_rmv_liter_per_min = Some(-5.0);
        expect_plan_error(
            deco_request,
            "Deco RMV must be greater than zero when configured.",
        );
    }

    #[test]
    fn calculates_oc_per_gas_volume_totals_and_respects_optional_rmv() {
        let mut request = default_request();
        request.dive_profile.target_depth_meter = 45.0;
        request.dive_profile.bottom_time_min = 20.0;
        request.configuration.gas_rack.push(ean50_deco_gas());
        request.configuration.gas_rack.push(oxygen_deco_gas());

        let result = calculate_plan(request.clone()).expect("multi-gas OC plan");
        let volume = result
            .gas_volume_plan
            .as_ref()
            .expect("default OC plan includes gas volume projection");
        assert_eq!(volume.bottom_rmv_liter_per_min, 20.0);
        assert_eq!(volume.deco_rmv_liter_per_min, 15.0);
        assert_eq!(volume.gas_totals.len(), 3);
        assert!(volume.total_surface_volume_liter > 0.0);
        let summed: f64 = volume
            .gas_totals
            .iter()
            .map(|total| total.surface_volume_liter)
            .sum();
        assert!((summed - volume.total_surface_volume_liter).abs() < 1e-6);

        // Clearing deco RMV falls back to bottom RMV for both phases.
        let mut fallback_request = request.clone();
        fallback_request
            .configuration
            .planner_setup
            .deco_rmv_liter_per_min = None;
        let fallback_result = calculate_plan(fallback_request).expect("bottom-only RMV plan");
        let fallback_volume = fallback_result
            .gas_volume_plan
            .as_ref()
            .expect("bottom-only RMV calculates volume");
        assert_eq!(fallback_volume.deco_rmv_liter_per_min, 20.0);
        assert!(fallback_volume.total_surface_volume_liter > volume.total_surface_volume_liter);

        // Clearing both RMVs disables OC gas volume projection.
        request.configuration.planner_setup.bottom_rmv_liter_per_min = None;
        request.configuration.planner_setup.deco_rmv_liter_per_min = None;
        let disabled_result = calculate_plan(request).expect("plan without RMV");
        assert!(disabled_result.gas_volume_plan.is_none());
    }

    #[test]
    fn rejects_invalid_ccr_diluents() {
        let mut unmarked_request = default_request();
        unmarked_request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        unmarked_request.configuration.gas_rack[0].is_diluent = false;

        expect_plan_error(
            unmarked_request,
            "Selected dive profile gas 'Air' must be marked as a CCR diluent.",
        );

        let mut inert_free_request = default_request();
        inert_free_request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        inert_free_request.configuration.gas_rack[0].f_o2 = 1.0;
        inert_free_request.configuration.gas_rack[0].f_n2 = 0.0;
        inert_free_request.configuration.gas_rack[0].max_operating_depth_meter = 6.0;
        inert_free_request
            .configuration
            .gas_thresholds
            .bottom_gas_po2_mod_bar = 1.65;
        inert_free_request.dive_profile.target_depth_meter = 6.0;

        expect_plan_error(
            inert_free_request,
            "Selected dive profile gas 'Air' must include a nonzero inert diluent fraction for CCR mode.",
        );
    }

    #[test]
    fn rejects_empty_gas_rack() {
        let mut request = default_request();
        request.configuration.gas_rack.clear();

        expect_plan_error(request, "At least one gas must be configured.");
    }

    #[test]
    fn rejects_invalid_gas_identity() {
        let mut blank_id_request = default_request();
        blank_id_request.configuration.gas_rack[0].id = " ".to_string();

        expect_plan_error(blank_id_request, "Gas 1 must have an id.");

        let mut duplicate_id_request = default_request();
        let duplicate_gas = duplicate_id_request.configuration.gas_rack[0].clone();
        duplicate_id_request
            .configuration
            .gas_rack
            .push(duplicate_gas);

        expect_plan_error(
            duplicate_id_request,
            "Gas id 'cyl_default_01' must be unique.",
        );

        let mut blank_name_request = default_request();
        blank_name_request.configuration.gas_rack[0].name = " ".to_string();

        expect_plan_error(blank_name_request, "Gas 'cyl_default_01' must have a name.");
    }

    #[test]
    fn rejects_gas_fractions_outside_supported_range() {
        let mut request = default_request();
        request.configuration.gas_rack[0].f_o2 = 1.2;

        expect_plan_error(request, "Gas 'Air' fractions must be between 0.0 and 1.0.");
    }

    #[test]
    fn rejects_gas_fractions_that_do_not_sum_to_one() {
        let mut request = default_request();
        request.configuration.gas_rack[0].f_n2 = 0.78;

        expect_plan_error(request, "Gas 'Air' fractions must sum to 1.0.");
    }

    #[test]
    fn rejects_invalid_deco_switch_depths() {
        let mut request = default_request();
        let mut deco_gas = ean50_deco_gas();
        deco_gas.switch_depth_meter = -1.0;
        request.configuration.gas_rack.push(deco_gas);

        expect_plan_error(
            request,
            "Gas 'EAN50 Deco' switch depth must be zero or greater.",
        );

        let mut request = default_request();
        let mut deco_gas = ean50_deco_gas();
        deco_gas.switch_depth_meter = 24.0;
        request.configuration.gas_rack.push(deco_gas);

        expect_plan_error(
            request,
            "Gas 'EAN50 Deco' switch depth must not exceed maximum operating depth.",
        );
    }

    #[test]
    fn rejects_invalid_travel_switch_depths() {
        let mut request = default_request();
        let mut travel_gas = ean32_travel_gas();
        travel_gas.switch_depth_meter = 33.0;
        request.configuration.gas_rack.push(travel_gas);

        expect_plan_error(
            request,
            "Gas 'EAN32 Travel' switch depth must not exceed maximum operating depth.",
        );
    }

    #[test]
    fn applies_mod_po2_limits_by_gas_usage() {
        let mut bottom_request = default_request();
        bottom_request.configuration.gas_rack[0].max_operating_depth_meter = 57.0;

        expect_plan_error(
            bottom_request,
            "Gas 'Air' maximum operating depth exceeds configured bottom/travel gas pO2 MOD limit.",
        );

        let mut travel_request = default_request();
        let mut travel_gas = ean32_travel_gas();
        travel_gas.max_operating_depth_meter = 34.0;
        travel_request.configuration.gas_rack.push(travel_gas);

        expect_plan_error(
            travel_request,
            "Gas 'EAN32 Travel' maximum operating depth exceeds configured bottom/travel gas pO2 MOD limit.",
        );

        let mut deco_request = default_request();
        let mut deco_gas = ean50_deco_gas();
        deco_gas.max_operating_depth_meter = 30.0;
        deco_gas.switch_depth_meter = 21.0;
        deco_request.configuration.gas_rack.push(deco_gas);

        expect_plan_error(
            deco_request,
            "Gas 'EAN50 Deco' maximum operating depth exceeds configured deco gas pO2 MOD limit.",
        );
    }

    #[test]
    fn repetitive_dive_carries_residual_nitrogen_shortens_ndl_and_extends_deco() {
        let profile = SquareDiveProfileInput {
            target_depth_meter: 30.0,
            bottom_time_min: 20.0,
            gas_id: "cyl_default_01".to_string(),
            segments: None,
        };

        let short_si = calculate_repetitive_plan(RepetitiveDivePlanRequest {
            configuration: default_configuration(),
            dives: vec![
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: profile.clone(),
                },
                RepetitiveDiveInput {
                    surface_interval_min: Some(45.0),
                    dive_profile: profile.clone(),
                },
            ],
        })
        .expect("short-SI repetitive plan");

        let long_si = calculate_repetitive_plan(RepetitiveDivePlanRequest {
            configuration: default_configuration(),
            dives: vec![
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: profile.clone(),
                },
                RepetitiveDiveInput {
                    surface_interval_min: Some(240.0),
                    dive_profile: profile,
                },
            ],
        })
        .expect("long-SI repetitive plan");

        assert_eq!(short_si.dives.len(), 2);
        let dive1 = &short_si.dives[0];
        let dive2_short = &short_si.dives[1];
        let dive2_long = &long_si.dives[1];

        // Residual N2 carried into Dive 2 start snapshot exceeds Dive 1 surface equilibrium.
        let dive1_start_n2 = dive1.plan.tissue_snapshots[0].compartments[4].nitrogen_bar;
        let dive2_start_n2 = dive2_short.plan.tissue_snapshots[0].compartments[4].nitrogen_bar;
        assert!(dive2_start_n2 > dive1_start_n2);

        // Residual loading increases deco time compared to Dive 1 and longer SI.
        assert!(
            dive2_short
                .plan
                .ascent_schedule
                .total_decompression_stop_time_min
                > dive1.plan.ascent_schedule.total_decompression_stop_time_min
        );
        assert!(
            dive2_short
                .plan
                .ascent_schedule
                .total_decompression_stop_time_min
                > dive2_long
                    .plan
                    .ascent_schedule
                    .total_decompression_stop_time_min
        );

        // On a 21m second dive after a 60 min SI, medium compartments significantly cut NDL.
        let fresh_21m = calculate_plan(DivePlanRequest {
            configuration: default_configuration(),
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 21.0,
                bottom_time_min: 15.0,
                gas_id: "cyl_default_01".to_string(),
                segments: None,
            },
        })
        .expect("fresh 21m plan");
        let rep_21m = calculate_repetitive_plan(RepetitiveDivePlanRequest {
            configuration: default_configuration(),
            dives: vec![
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: SquareDiveProfileInput {
                        target_depth_meter: 30.0,
                        bottom_time_min: 20.0,
                        gas_id: "cyl_default_01".to_string(),
                        segments: None,
                    },
                },
                RepetitiveDiveInput {
                    surface_interval_min: Some(60.0),
                    dive_profile: SquareDiveProfileInput {
                        target_depth_meter: 21.0,
                        bottom_time_min: 15.0,
                        gas_id: "cyl_default_01".to_string(),
                        segments: None,
                    },
                },
            ],
        })
        .expect("repetitive 21m plan");
        assert!(
            rep_21m.dives[1].plan.no_decompression_limit_min < fresh_21m.no_decompression_limit_min
        );
    }

    #[test]
    fn repetitive_dive_decays_cns_with_90_min_half_time_and_accumulates_daily_otu_and_gas() {
        let mut config = default_configuration();
        config.gas_rack.push(ean50_deco_gas());
        let profile = SquareDiveProfileInput {
            target_depth_meter: 36.0,
            bottom_time_min: 20.0,
            gas_id: "cyl_default_01".to_string(),
            segments: None,
        };

        let result = calculate_repetitive_plan(RepetitiveDivePlanRequest {
            configuration: config,
            dives: vec![
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: profile.clone(),
                },
                RepetitiveDiveInput {
                    surface_interval_min: Some(90.0),
                    dive_profile: profile,
                },
            ],
        })
        .expect("two-dive day plan");

        let dive1 = &result.dives[0];
        let dive2 = &result.dives[1];
        assert!(dive1.ending_cns_percent > 0.0);
        // 90-minute surface interval decays CNS% by exactly half.
        assert!((dive2.starting_cns_percent - dive1.ending_cns_percent * 0.5).abs() < 1e-6);
        assert!(
            (dive2.ending_cns_percent - (dive2.starting_cns_percent + dive2.dive_cns_percent))
                .abs()
                < 1e-6
        );
        // Daily OTU accumulates directly across dives.
        assert!((dive2.starting_otu - dive1.ending_otu).abs() < 1e-6);
        assert!((result.total_daily_otu - dive2.ending_otu).abs() < 1e-6);
        assert!((result.total_surface_interval_min - 90.0).abs() < 1e-6);

        // Day gas totals equal the sum of individual dive gas totals.
        let day_total_gas = result
            .total_surface_volume_liter
            .expect("OC repetitive day gas volume");
        let sum_dives = dive1
            .plan
            .gas_volume_plan
            .as_ref()
            .expect("dive 1 gas")
            .total_surface_volume_liter
            + dive2
                .plan
                .gas_volume_plan
                .as_ref()
                .expect("dive 2 gas")
                .total_surface_volume_liter;
        assert!((day_total_gas - sum_dives).abs() < 1e-6);
    }

    #[test]
    fn repetitive_trimix_dive_carries_residual_helium_across_surface_interval() {
        let mut config = default_configuration();
        config
            .gas_rack
            .push(crate::engine::test_support::trimix_18_45_bottom_gas());
        config.gas_rack.push(ean50_deco_gas());
        let trimix_id = config.gas_rack[1].id.clone();
        let result = calculate_repetitive_plan(RepetitiveDivePlanRequest {
            configuration: config,
            dives: vec![
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: SquareDiveProfileInput {
                        target_depth_meter: 55.0,
                        bottom_time_min: 15.0,
                        gas_id: trimix_id,
                        segments: None,
                    },
                },
                RepetitiveDiveInput {
                    surface_interval_min: Some(60.0),
                    dive_profile: SquareDiveProfileInput {
                        target_depth_meter: 24.0,
                        bottom_time_min: 20.0,
                        gas_id: "cyl_default_01".to_string(),
                        segments: None,
                    },
                },
            ],
        })
        .expect("trimix + air repetitive day");

        let dive2_start = &result.dives[1].plan.tissue_snapshots[0];
        assert!(
            dive2_start.compartments.iter().any(|c| c.helium_bar > 0.01),
            "residual helium should persist into Dive 2 after a 60 min surface interval"
        );
    }

    #[test]
    fn repetitive_plan_rejects_empty_dives_and_invalid_surface_intervals() {
        let empty = calculate_repetitive_plan(RepetitiveDivePlanRequest {
            configuration: default_configuration(),
            dives: Vec::new(),
        });
        assert!(empty.is_err());

        let missing_si = calculate_repetitive_plan(RepetitiveDivePlanRequest {
            configuration: default_configuration(),
            dives: vec![
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: default_request().dive_profile,
                },
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: default_request().dive_profile,
                },
            ],
        });
        assert!(missing_si
            .expect_err("Dive 2 without SI should fail")
            .to_string()
            .contains("surface interval greater than 0"));
    }

    #[test]
    fn validates_turn_pressure_contingency_and_cylinder_bounds() {
        let mut bad_floor = default_request();
        bad_floor
            .configuration
            .planner_setup
            .turn_pressure
            .reserve_floor_bar = -1.0;
        expect_plan_error(bad_floor, "Reserve floor pressure must be zero or greater.");

        let mut bad_mult = default_request();
        bad_mult
            .configuration
            .planner_setup
            .turn_pressure
            .min_gas_rmv_multiplier = 0.0;
        expect_plan_error(
            bad_mult,
            "Minimum Gas RMV multiplier must be greater than zero.",
        );

        let mut bad_solve = default_request();
        bad_solve
            .configuration
            .planner_setup
            .turn_pressure
            .min_gas_problem_solving_min = -0.5;
        expect_plan_error(
            bad_solve,
            "Minimum Gas problem-solving time must be zero or greater.",
        );

        let mut bad_extra_time = default_request();
        bad_extra_time
            .configuration
            .planner_setup
            .contingencies
            .extra_time_min = 0.0;
        expect_plan_error(
            bad_extra_time,
            "Contingency extra time must be greater than zero.",
        );

        let mut bad_extra_depth = default_request();
        bad_extra_depth
            .configuration
            .planner_setup
            .contingencies
            .extra_depth_meter = f64::NAN;
        expect_plan_error(
            bad_extra_depth,
            "Contingency extra depth must be greater than zero.",
        );

        let mut bad_tank_vol = default_request();
        bad_tank_vol.configuration.gas_rack[0].tank_volume_liter = Some(0.0);
        expect_plan_error(
            bad_tank_vol,
            "Gas 'Air' tank volume must be greater than zero when configured.",
        );

        let mut bad_start_p = default_request();
        bad_start_p.configuration.gas_rack[0].start_pressure_bar = Some(-200.0);
        expect_plan_error(
            bad_start_p,
            "Gas 'Air' starting pressure must be greater than zero when configured.",
        );
    }

    #[test]
    fn emits_cylinder_adequacy_warnings_for_below_reserve_and_insufficient_gas() {
        // Small 10L @ 200 bar on 30m / 20 min air dive: consumes ~1800 L = 180 bar -> end ~20 bar (BelowReserve)
        let mut below_reserve_req = default_request();
        below_reserve_req.configuration.gas_rack[0].tank_volume_liter = Some(10.0);
        below_reserve_req.configuration.gas_rack[0].start_pressure_bar = Some(200.0);
        let below_result = calculate_plan(below_reserve_req).expect("below reserve plan");
        let below_cyl = below_result
            .gas_volume_plan
            .as_ref()
            .expect("gas volume plan")
            .gas_totals[0]
            .cylinder
            .as_ref()
            .expect("cylinder accounting");
        assert_eq!(
            below_cyl.adequacy_status,
            Some(GasAdequacyStatus::BelowReserve)
        );
        assert!(
            below_result
                .warnings
                .iter()
                .any(|w| w.contains("below the configured reserve")),
            "expected below-reserve warning, got: {:?}",
            below_result.warnings
        );

        // Tiny 5L @ 200 bar on 30m / 20 min air dive: consumes > 1000 L -> Insufficient
        let mut insufficient_req = default_request();
        insufficient_req.configuration.gas_rack[0].tank_volume_liter = Some(5.0);
        insufficient_req.configuration.gas_rack[0].start_pressure_bar = Some(200.0);
        let insuff_result = calculate_plan(insufficient_req).expect("insufficient plan");
        let insuff_cyl = insuff_result
            .gas_volume_plan
            .as_ref()
            .expect("gas volume plan")
            .gas_totals[0]
            .cylinder
            .as_ref()
            .expect("cylinder accounting");
        assert_eq!(
            insuff_cyl.adequacy_status,
            Some(GasAdequacyStatus::Insufficient)
        );
        assert!(
            insuff_result
                .warnings
                .iter()
                .any(|w| w.contains("exceeds configured cylinder capacity")),
            "expected insufficient-capacity warning, got: {:?}",
            insuff_result.warnings
        );
    }
}
