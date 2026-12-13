use serde::Serialize;

use super::super::error::PlanError;
use super::super::gas::gas_po2_at_depth_bar;
use super::super::runtime::{self, RuntimeEvent, TissueSnapshot};
use super::super::settings::{GasRackEntry, GasUsageType, RebreatherMode};
use super::super::tissue::{
    surface_equilibrium, surface_interval_offgas, tissue_state_from_snapshot, TissueState,
};
use super::super::toxicity::{
    build_oxygen_toxicity_projection, decay_cns_percent_for_surface_interval,
};
use super::{
    calculate_plan_from_tissues, normalized_profile_segments, validate_plan_request,
    validate_repetitive_plan_request, DivePlanRequest, DivePlanResult, DiveProfileSegmentInput,
    RepetitiveDivePlanRequest, SquareDiveProfileInput,
};

const DEPTH_TOLERANCE_METER: f64 = 1e-6;

/// High-level grouping of a contingency scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContingencyCategory {
    /// Deeper depth and/or longer bottom duration than planned.
    ProfileOverrun,
    /// Loss of one or more open-circuit decompression gases.
    LostGas,
}

/// Specific contingency perturbation applied to the base dive plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ContingencyScenarioKind {
    /// Added bottom duration (`+Δt` minutes) at the deepest profile segment.
    TimeExceeded {
        /// Added bottom duration in minutes.
        extra_time_min: f64,
    },
    /// Added target depth (`+Δd` meters) at the deepest profile segment(s).
    DepthExceeded {
        /// Added depth in meters.
        extra_depth_meter: f64,
    },
    /// Combined added depth (`+Δd`) and added bottom time (`+Δt`).
    DepthAndTimeExceeded {
        /// Added depth in meters.
        extra_depth_meter: f64,
        /// Added bottom duration in minutes.
        extra_time_min: f64,
    },
    /// Loss of one configured open-circuit decompression gas.
    LostGas {
        /// Identifier of the dropped decompression gas.
        gas_id: String,
        /// Human-readable name of the dropped decompression gas.
        gas_name: String,
    },
    /// Loss of all configured open-circuit decompression gases (bottom/travel gas only).
    LostAllDeco,
}

/// Calculated decompression metrics and full schedule for a contingency scenario.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContingencyCalculatedPlan {
    /// Maximum profile depth in meters for this scenario.
    pub max_depth_meter: f64,
    /// Total planned bottom duration (sum of profile segments) in minutes.
    pub bottom_time_min: f64,
    /// Total dive runtime in minutes.
    pub total_runtime_min: f64,
    /// Time to surface (TTS) from end of bottom profile to surface in minutes.
    pub tts_min: f64,
    /// Delta TTS relative to the base plan (`scenario_tts - base_tts`) in minutes.
    pub delta_tts_min: f64,
    /// Delta total decompression stop time relative to the base plan in minutes.
    pub delta_deco_time_min: i64,
    /// Delta total dive runtime relative to the base plan in minutes.
    pub delta_runtime_min: f64,
    /// Ending CNS% (including any repetitive carry-over).
    pub ending_cns_percent: f64,
    /// Ending cumulative daily OTU (including any repetitive carry-over).
    pub ending_otu: f64,
    /// Explicit MOD violation warnings when depth overrun exceeds a gas's configured MOD.
    pub mod_exceeded_warnings: Vec<String>,
    /// Complete calculated decompression plan for this contingency scenario.
    pub plan: DivePlanResult,
}

/// Calculation outcome for a single contingency scenario.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ContingencyOutcome {
    /// Contingency calculated successfully.
    Calculated(Box<ContingencyCalculatedPlan>),
    /// Contingency could not be calculated (for example, hypoxic ascent gas violation).
    Unavailable {
        /// Human-readable reason the contingency could not be calculated.
        reason: String,
    },
}

/// One generated contingency scenario and its calculation outcome.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContingencyScenarioResult {
    /// Stable scenario identifier suitable for UI selection and keying.
    pub id: String,
    /// Concise metric label (e.g., `"+3 min"`, `"+5 m"`, `"Lost EAN50 Deco"`).
    pub label: String,
    /// Scenario category (`ProfileOverrun` or `LostGas`).
    pub category: ContingencyCategory,
    /// Exact perturbation applied to produce this scenario.
    pub kind: ContingencyScenarioKind,
    /// Calculation outcome.
    pub outcome: ContingencyOutcome,
}

/// Complete contingency schedule suite generated for a dive plan.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContingencyPlanResult {
    /// Base plan maximum profile depth in meters.
    pub base_max_depth_meter: f64,
    /// Base plan bottom duration (sum of profile segments) in minutes.
    pub base_bottom_time_min: f64,
    /// Base plan total runtime in minutes.
    pub base_runtime_min: f64,
    /// Base plan TTS (time from end of bottom profile to surface) in minutes.
    pub base_tts_min: f64,
    /// Base plan total decompression stop time in minutes.
    pub base_deco_time_min: u32,
    /// Base plan ending CNS% (including any repetitive carry-over).
    pub base_ending_cns_percent: f64,
    /// Base plan ending daily OTU (including any repetitive carry-over).
    pub base_ending_otu: f64,
    /// Generated contingency scenarios ordered as Profile Overruns followed by Lost Gas schedules.
    pub scenarios: Vec<ContingencyScenarioResult>,
}

/// Calculates What-If depth/time overrun and open-circuit Lost Gas contingency schedules
/// for a standalone surface-equilibrated dive plan.
///
/// Uses offsets and Lost Gas options configured in
/// `request.configuration.planner_setup.contingencies`.
///
/// # Errors
///
/// Returns [`PlanError`] if `request` fails base validation or the base plan cannot be calculated.
pub fn calculate_contingencies(
    request: &DivePlanRequest,
) -> Result<ContingencyPlanResult, PlanError> {
    validate_plan_request(request)?;
    let surface_inspired =
        super::super::gas::surface_air_inspired_pressures(&request.configuration.environment);
    let initial_tissues = surface_equilibrium(surface_inspired);
    calculate_contingencies_from_tissues(request, initial_tissues, 0.0, 0.0)
}

/// Calculates contingency schedules starting from a pre-dive [`TissueSnapshot`] and residual
/// oxygen toxicity (useful for Dive 2+ in an already-computed repetitive day plan).
///
/// # Errors
///
/// Returns [`PlanError`] if `request` fails validation, `starting_cns_percent` or `starting_otu`
/// is non-finite or negative, the tissue snapshot does not contain 16 valid ordered compartments,
/// or the base plan cannot be calculated.
pub fn calculate_contingencies_from_snapshot(
    request: &DivePlanRequest,
    initial_snapshot: &TissueSnapshot,
    starting_cns_percent: f64,
    starting_otu: f64,
) -> Result<ContingencyPlanResult, PlanError> {
    validate_plan_request(request)?;
    if !starting_cns_percent.is_finite() || starting_cns_percent < 0.0 {
        return Err(PlanError::new(
            "Starting CNS percent must be a finite number zero or greater.",
        ));
    }
    if !starting_otu.is_finite() || starting_otu < 0.0 {
        return Err(PlanError::new(
            "Starting OTU must be a finite number zero or greater.",
        ));
    }
    let initial_tissues = tissue_state_from_snapshot(initial_snapshot).ok_or_else(|| {
        PlanError::new("Unable to extract 16-compartment starting tissue state from snapshot.")
    })?;
    calculate_contingencies_from_tissues(
        request,
        initial_tissues,
        starting_cns_percent,
        starting_otu,
    )
}

/// Calculates contingency schedules for a specific zero-based `dive_index` inside a
/// [`RepetitiveDivePlanRequest`], carrying exact post-surface-interval residual tissues,
/// NOAA 90-minute CNS% decay, and cumulative daily OTU from preceding dives.
///
/// # Errors
///
/// Returns [`PlanError`] if `request` fails validation, `dive_index` is out of range,
/// or any preceding dive fails calculation.
pub fn calculate_repetitive_dive_contingencies(
    request: &RepetitiveDivePlanRequest,
    dive_index: usize,
) -> Result<ContingencyPlanResult, PlanError> {
    validate_repetitive_plan_request(request)?;
    if dive_index >= request.dives.len() {
        return Err(PlanError::new(format!(
            "Dive index {} is out of range for a {}-dive repetitive plan.",
            dive_index,
            request.dives.len()
        )));
    }

    let surface_inspired =
        super::super::gas::surface_air_inspired_pressures(&request.configuration.environment);
    let mut current_tissues = surface_equilibrium(surface_inspired);
    let mut current_cns = 0.0;
    let mut current_otu = 0.0;

    for (index, dive_input) in request.dives.iter().enumerate() {
        if index > 0 {
            let si = dive_input.surface_interval_min.unwrap_or(0.0);
            current_tissues =
                surface_interval_offgas(current_tissues, &request.configuration.environment, si);
            current_cns = decay_cns_percent_for_surface_interval(current_cns, si);
        }

        let dive_request = DivePlanRequest {
            configuration: request.configuration.clone(),
            dive_profile: dive_input.dive_profile.clone(),
        };

        if index == dive_index {
            return calculate_contingencies_from_tissues(
                &dive_request,
                current_tissues,
                current_cns,
                current_otu,
            );
        }

        let plan = calculate_plan_from_tissues(&dive_request, current_tissues)?;
        let toxicity = build_oxygen_toxicity_projection(&plan.runtime_exposures);
        current_cns += toxicity.as_ref().map_or(0.0, |tox| tox.total_cns_percent);
        current_otu += toxicity.as_ref().map_or(0.0, |tox| tox.total_otu);
        current_tissues = plan
            .tissue_snapshots
            .last()
            .and_then(tissue_state_from_snapshot)
            .ok_or_else(|| {
                PlanError::new(format!(
                    "Unable to extract ending tissue state from Dive {}.",
                    index + 1
                ))
            })?;
    }

    Err(PlanError::new("Target dive index not reached."))
}

struct BaseMetrics {
    max_depth_meter: f64,
    bottom_time_min: f64,
    runtime_min: f64,
    tts_min: f64,
    deco_time_min: u32,
    ending_cns_percent: f64,
    ending_otu: f64,
}

fn calculate_contingencies_from_tissues(
    request: &DivePlanRequest,
    initial_tissues: TissueState,
    starting_cns_percent: f64,
    starting_otu: f64,
) -> Result<ContingencyPlanResult, PlanError> {
    let base_plan = calculate_plan_from_tissues(request, initial_tissues)?;
    let base_segments = normalized_profile_segments(&request.dive_profile)?;
    let base_max_depth_meter = max_segment_depth(&base_segments);
    let base_bottom_time_min = total_segment_duration(&base_segments);
    let base_runtime_min = runtime::total_runtime_min(&base_plan.runtime_timeline);
    let base_tts_min = ascent_tts_min(&base_plan.runtime_timeline);
    let base_deco_time_min = base_plan.ascent_schedule.total_decompression_stop_time_min;
    let base_tox = build_oxygen_toxicity_projection(&base_plan.runtime_exposures);
    let base_ending_cns_percent =
        starting_cns_percent + base_tox.as_ref().map_or(0.0, |tox| tox.total_cns_percent);
    let base_ending_otu = starting_otu + base_tox.as_ref().map_or(0.0, |tox| tox.total_otu);

    let base = BaseMetrics {
        max_depth_meter: base_max_depth_meter,
        bottom_time_min: base_bottom_time_min,
        runtime_min: base_runtime_min,
        tts_min: base_tts_min,
        deco_time_min: base_deco_time_min,
        ending_cns_percent: base_ending_cns_percent,
        ending_otu: base_ending_otu,
    };

    let cfg = &request.configuration.planner_setup.contingencies;
    let mut scenarios = Vec::new();

    // 1. Time exceeded (+Δt)
    {
        let mut overrun_request = request.clone();
        overrun_request.dive_profile =
            apply_profile_overrun(&base_segments, 0.0, cfg.extra_time_min);
        let outcome = evaluate_scenario(
            &overrun_request,
            initial_tissues,
            starting_cns_percent,
            starting_otu,
            &base,
            Vec::new(),
        );
        scenarios.push(ContingencyScenarioResult {
            id: "overrun-time".to_string(),
            label: format!("+{} min", format_compact(cfg.extra_time_min)),
            category: ContingencyCategory::ProfileOverrun,
            kind: ContingencyScenarioKind::TimeExceeded {
                extra_time_min: cfg.extra_time_min,
            },
            outcome,
        });
    }

    // 2. Depth exceeded (+Δd)
    {
        let (overrun_request, mod_warnings) =
            build_depth_overrun_request(request, &base_segments, cfg.extra_depth_meter, 0.0);
        let outcome = evaluate_scenario(
            &overrun_request,
            initial_tissues,
            starting_cns_percent,
            starting_otu,
            &base,
            mod_warnings,
        );
        scenarios.push(ContingencyScenarioResult {
            id: "overrun-depth".to_string(),
            label: format!("+{} m", format_compact(cfg.extra_depth_meter)),
            category: ContingencyCategory::ProfileOverrun,
            kind: ContingencyScenarioKind::DepthExceeded {
                extra_depth_meter: cfg.extra_depth_meter,
            },
            outcome,
        });
    }

    // 3. Depth & time exceeded (+Δt & +Δd)
    {
        let (overrun_request, mod_warnings) = build_depth_overrun_request(
            request,
            &base_segments,
            cfg.extra_depth_meter,
            cfg.extra_time_min,
        );
        let outcome = evaluate_scenario(
            &overrun_request,
            initial_tissues,
            starting_cns_percent,
            starting_otu,
            &base,
            mod_warnings,
        );
        scenarios.push(ContingencyScenarioResult {
            id: "overrun-depth-time".to_string(),
            label: format!(
                "+{} min & +{} m",
                format_compact(cfg.extra_time_min),
                format_compact(cfg.extra_depth_meter)
            ),
            category: ContingencyCategory::ProfileOverrun,
            kind: ContingencyScenarioKind::DepthAndTimeExceeded {
                extra_depth_meter: cfg.extra_depth_meter,
                extra_time_min: cfg.extra_time_min,
            },
            outcome,
        });
    }

    // 4. Open-circuit Lost Deco Gas contingencies
    if matches!(
        request.configuration.rebreather_setup.mode,
        RebreatherMode::Oc
    ) && cfg.include_lost_gas
    {
        let mut removable_deco_gases: Vec<&GasRackEntry> = request
            .configuration
            .gas_rack
            .iter()
            .filter(|gas| {
                matches!(gas.usage_type, GasUsageType::Deco)
                    && !base_segments.iter().any(|seg| seg.gas_id == gas.id)
            })
            .collect();

        // Order deepest switch depth first (e.g., EAN50 @ 21m, then O2 @ 6m).
        removable_deco_gases.sort_by(|a, b| {
            b.switch_depth_meter
                .total_cmp(&a.switch_depth_meter)
                .then_with(|| a.id.cmp(&b.id))
        });

        for lost_gas in &removable_deco_gases {
            let mut lost_request = request.clone();
            lost_request
                .configuration
                .gas_rack
                .retain(|gas| gas.id != lost_gas.id);
            let outcome = evaluate_scenario(
                &lost_request,
                initial_tissues,
                starting_cns_percent,
                starting_otu,
                &base,
                Vec::new(),
            );
            scenarios.push(ContingencyScenarioResult {
                id: format!("lost-gas-{}", lost_gas.id),
                label: format!("Lost {}", lost_gas.name),
                category: ContingencyCategory::LostGas,
                kind: ContingencyScenarioKind::LostGas {
                    gas_id: lost_gas.id.clone(),
                    gas_name: lost_gas.name.clone(),
                },
                outcome,
            });
        }

        if cfg.include_lost_all_deco && removable_deco_gases.len() >= 2 {
            let removable_ids: Vec<&str> = removable_deco_gases
                .iter()
                .map(|gas| gas.id.as_str())
                .collect();
            let mut lost_all_request = request.clone();
            lost_all_request
                .configuration
                .gas_rack
                .retain(|gas| !removable_ids.contains(&gas.id.as_str()));
            let outcome = evaluate_scenario(
                &lost_all_request,
                initial_tissues,
                starting_cns_percent,
                starting_otu,
                &base,
                Vec::new(),
            );
            scenarios.push(ContingencyScenarioResult {
                id: "lost-all-deco".to_string(),
                label: "Lost All Deco".to_string(),
                category: ContingencyCategory::LostGas,
                kind: ContingencyScenarioKind::LostAllDeco,
                outcome,
            });
        }
    }

    Ok(ContingencyPlanResult {
        base_max_depth_meter: base.max_depth_meter,
        base_bottom_time_min: base.bottom_time_min,
        base_runtime_min: base.runtime_min,
        base_tts_min: base.tts_min,
        base_deco_time_min: base.deco_time_min,
        base_ending_cns_percent: base.ending_cns_percent,
        base_ending_otu: base.ending_otu,
        scenarios,
    })
}

fn evaluate_scenario(
    request: &DivePlanRequest,
    initial_tissues: TissueState,
    starting_cns_percent: f64,
    starting_otu: f64,
    base: &BaseMetrics,
    mod_exceeded_warnings: Vec<String>,
) -> ContingencyOutcome {
    let segments = match normalized_profile_segments(&request.dive_profile) {
        Ok(segments) => segments,
        Err(error) => {
            return ContingencyOutcome::Unavailable {
                reason: error.to_string(),
            };
        }
    };

    match calculate_plan_from_tissues(request, initial_tissues) {
        Ok(plan) => {
            let max_depth_meter = max_segment_depth(&segments);
            let bottom_time_min = total_segment_duration(&segments);
            let total_runtime_min = runtime::total_runtime_min(&plan.runtime_timeline);
            let tts_min = ascent_tts_min(&plan.runtime_timeline);
            let deco_time_min = plan.ascent_schedule.total_decompression_stop_time_min;
            let toxicity = build_oxygen_toxicity_projection(&plan.runtime_exposures);
            let ending_cns_percent =
                starting_cns_percent + toxicity.as_ref().map_or(0.0, |tox| tox.total_cns_percent);
            let ending_otu = starting_otu + toxicity.as_ref().map_or(0.0, |tox| tox.total_otu);

            ContingencyOutcome::Calculated(Box::new(ContingencyCalculatedPlan {
                max_depth_meter,
                bottom_time_min,
                total_runtime_min,
                tts_min,
                delta_tts_min: tts_min - base.tts_min,
                delta_deco_time_min: i64::from(deco_time_min) - i64::from(base.deco_time_min),
                delta_runtime_min: total_runtime_min - base.runtime_min,
                ending_cns_percent,
                ending_otu,
                mod_exceeded_warnings,
                plan,
            }))
        }
        Err(error) => ContingencyOutcome::Unavailable {
            reason: error.to_string(),
        },
    }
}

fn apply_profile_overrun(
    base_segments: &[DiveProfileSegmentInput],
    extra_depth_meter: f64,
    extra_time_min: f64,
) -> SquareDiveProfileInput {
    let mut shifted = base_segments.to_vec();
    let max_depth = max_segment_depth(&shifted);

    if extra_depth_meter > 0.0 {
        for segment in &mut shifted {
            if (segment.target_depth_meter - max_depth).abs() <= DEPTH_TOLERANCE_METER {
                segment.target_depth_meter += extra_depth_meter;
            }
        }
    }

    if extra_time_min > 0.0 {
        let new_max_depth = max_segment_depth(&shifted);
        if let Some(deepest) = shifted.iter_mut().rev().find(|segment| {
            (segment.target_depth_meter - new_max_depth).abs() <= DEPTH_TOLERANCE_METER
        }) {
            deepest.duration_min += extra_time_min;
        }
    }

    let first = shifted.first().cloned().unwrap_or(DiveProfileSegmentInput {
        target_depth_meter: 0.0,
        duration_min: 1.0,
        gas_id: String::new(),
    });

    SquareDiveProfileInput {
        target_depth_meter: first.target_depth_meter,
        bottom_time_min: first.duration_min,
        gas_id: first.gas_id,
        segments: if shifted.len() > 1 {
            Some(shifted)
        } else {
            None
        },
    }
}

fn build_depth_overrun_request(
    request: &DivePlanRequest,
    base_segments: &[DiveProfileSegmentInput],
    extra_depth_meter: f64,
    extra_time_min: f64,
) -> (DivePlanRequest, Vec<String>) {
    let mut overrun_request = request.clone();
    overrun_request.dive_profile =
        apply_profile_overrun(base_segments, extra_depth_meter, extra_time_min);

    let shifted_segments = normalized_profile_segments(&overrun_request.dive_profile)
        .unwrap_or_else(|_| base_segments.to_vec());
    let mut mod_warnings = Vec::new();
    let mut warned_gas_ids = Vec::<String>::new();

    for segment in &shifted_segments {
        let Some(gas) = overrun_request
            .configuration
            .gas_rack
            .iter_mut()
            .find(|gas| gas.id == segment.gas_id)
        else {
            continue;
        };

        if segment.target_depth_meter > gas.max_operating_depth_meter + DEPTH_TOLERANCE_METER {
            let po2_bar = gas_po2_at_depth_bar(
                segment.target_depth_meter,
                &overrun_request.configuration.environment,
                gas,
            );
            if !warned_gas_ids.contains(&gas.id) {
                warned_gas_ids.push(gas.id.clone());
                mod_warnings.push(format!(
                    "MOD exceeded on {}: {:.1} m reaches pO2 {:.2} bar (configured MOD {:.1} m).",
                    gas.name, segment.target_depth_meter, po2_bar, gas.max_operating_depth_meter
                ));
            }
            // Allow the emergency decompression schedule to still compute at the overrun depth.
            gas.max_operating_depth_meter = segment.target_depth_meter;
        }
    }

    // In CCR mode, if a deeper overrun exceeds all bailout floor gases' MODs, relax the deepest
    // bottom bailout gas's MOD in the contingency simulation while emitting an explicit warning.
    if matches!(
        overrun_request.configuration.rebreather_setup.mode,
        RebreatherMode::Ccr
    ) {
        let new_max_depth = max_segment_depth(&shifted_segments);
        let has_capable_floor_bailout = overrun_request.configuration.gas_rack.iter().any(|gas| {
            gas.is_bailout
                && matches!(gas.usage_type, GasUsageType::Bottom)
                && new_max_depth <= gas.max_operating_depth_meter + DEPTH_TOLERANCE_METER
        });
        if !has_capable_floor_bailout {
            if let Some(deepest_bailout) = overrun_request
                .configuration
                .gas_rack
                .iter_mut()
                .filter(|gas| gas.is_bailout && matches!(gas.usage_type, GasUsageType::Bottom))
                .max_by(|a, b| {
                    a.max_operating_depth_meter
                        .total_cmp(&b.max_operating_depth_meter)
                        .then_with(|| a.f_o2.total_cmp(&b.f_o2))
                        .then_with(|| b.id.cmp(&a.id))
                })
            {
                let po2_bar = gas_po2_at_depth_bar(
                    new_max_depth,
                    &overrun_request.configuration.environment,
                    deepest_bailout,
                );
                mod_warnings.push(format!(
                    "Bailout floor gas '{}' MOD ({:.1} m) exceeded at {:.1} m (pO2 {:.2} bar).",
                    deepest_bailout.name,
                    deepest_bailout.max_operating_depth_meter,
                    new_max_depth,
                    po2_bar
                ));
                deepest_bailout.max_operating_depth_meter = new_max_depth;
            }
        }
    }

    (overrun_request, mod_warnings)
}

fn max_segment_depth(segments: &[DiveProfileSegmentInput]) -> f64 {
    segments
        .iter()
        .map(|segment| segment.target_depth_meter)
        .fold(0.0_f64, f64::max)
}

fn total_segment_duration(segments: &[DiveProfileSegmentInput]) -> f64 {
    segments.iter().map(|segment| segment.duration_min).sum()
}

fn ascent_tts_min(events: &[RuntimeEvent]) -> f64 {
    runtime::total_runtime_min(runtime::post_bottom_events(events))
}

fn format_compact(value: f64) -> String {
    let formatted = format!("{value:.1}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::super::super::settings::{default_global_settings, TurnPressureRule};
    use super::super::super::test_support::{
        ean50_deco_gas, oxygen_deco_gas, trimix_10_50_bottom_gas, trimix_18_45_bottom_gas,
    };
    use super::super::{
        calculate_plan, calculate_repetitive_plan, GasAdequacyStatus, RepetitiveDiveInput,
        TurnPressureDriver,
    };
    use super::*;

    fn trimix_oc_request() -> DivePlanRequest {
        let mut config = default_global_settings();
        let mut bottom = trimix_18_45_bottom_gas();
        bottom.tank_volume_liter = Some(24.0);
        bottom.start_pressure_bar = Some(200.0);
        let mut ean50 = ean50_deco_gas();
        ean50.tank_volume_liter = Some(11.1);
        ean50.start_pressure_bar = Some(200.0);
        let mut o2 = oxygen_deco_gas();
        o2.tank_volume_liter = Some(7.0);
        o2.start_pressure_bar = Some(200.0);
        config.gas_rack = vec![bottom, ean50, o2];

        DivePlanRequest {
            configuration: config,
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 45.0,
                bottom_time_min: 20.0,
                gas_id: "cyl_tx18_45".to_string(),
                segments: None,
            },
        }
    }

    #[test]
    fn generates_overruns_and_lost_gas_schedules_in_expected_order() {
        let request = trimix_oc_request();
        let result = calculate_contingencies(&request).expect("contingencies should calculate");

        assert_eq!(result.scenarios.len(), 6);
        assert_eq!(result.scenarios[0].label, "+3 min");
        assert_eq!(result.scenarios[1].label, "+5 m");
        assert_eq!(result.scenarios[2].label, "+3 min & +5 m");
        assert_eq!(result.scenarios[3].label, "Lost EAN50 Deco");
        assert_eq!(result.scenarios[4].label, "Lost Oxygen");
        assert_eq!(result.scenarios[5].label, "Lost All Deco");

        let tts = |idx: usize| match &result.scenarios[idx].outcome {
            ContingencyOutcome::Calculated(plan) => plan.tts_min,
            ContingencyOutcome::Unavailable { reason } => {
                panic!("scenario {idx} unexpectedly unavailable: {reason}")
            }
        };
        let deco = |idx: usize| match &result.scenarios[idx].outcome {
            ContingencyOutcome::Calculated(plan) => {
                plan.plan.ascent_schedule.total_decompression_stop_time_min
            }
            ContingencyOutcome::Unavailable { reason } => {
                panic!("scenario {idx} unexpectedly unavailable: {reason}")
            }
        };

        assert!(tts(0) > result.base_tts_min, "+3 min should increase TTS");
        assert!(tts(1) > result.base_tts_min, "+5 m should increase TTS");
        assert!(
            tts(2) >= tts(0) && tts(2) >= tts(1),
            "+3 min & +5 m should exceed single overruns"
        );
        assert!(
            deco(3) > result.base_deco_time_min,
            "Lost EAN50 should extend deco"
        );
        assert!(
            deco(4) > result.base_deco_time_min,
            "Lost O2 should extend deco"
        );
        assert!(
            deco(5) >= deco(3) && deco(5) >= deco(4),
            "Lost All Deco should be at least as long as losing one gas"
        );
    }

    #[test]
    fn single_deco_gas_omits_duplicate_lost_all_deco_row() {
        let mut request = trimix_oc_request();
        request
            .configuration
            .gas_rack
            .retain(|gas| gas.id != "oxygen_deco");

        let result = calculate_contingencies(&request).expect("contingencies should calculate");
        let labels: Vec<&str> = result
            .scenarios
            .iter()
            .map(|scenario| scenario.label.as_str())
            .collect();

        assert_eq!(
            labels,
            vec!["+3 min", "+5 m", "+3 min & +5 m", "Lost EAN50 Deco"]
        );
    }

    #[test]
    fn depth_overrun_past_mod_still_calculates_with_warning() {
        let mut request = DivePlanRequest {
            configuration: default_global_settings(),
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 52.0,
                bottom_time_min: 15.0,
                gas_id: "cyl_default_01".to_string(),
                segments: None,
            },
        };
        request.configuration.gas_rack.push(ean50_deco_gas());

        let result = calculate_contingencies(&request).expect("contingencies should calculate");
        let depth_scenario = &result.scenarios[1];
        match &depth_scenario.outcome {
            ContingencyOutcome::Calculated(calc) => {
                assert!((calc.max_depth_meter - 57.0).abs() < 1e-6);
                assert!(
                    !calc.mod_exceeded_warnings.is_empty(),
                    "expected MOD exceeded warning at 57 m on Air (MOD 54 m)"
                );
                assert!(calc.mod_exceeded_warnings[0].contains("MOD exceeded"));
            }
            ContingencyOutcome::Unavailable { reason } => {
                panic!("depth overrun past MOD should still compute schedule: {reason}");
            }
        }
    }

    #[test]
    fn hypoxic_bottom_gas_marks_lost_all_deco_unavailable_gracefully() {
        // Two-segment profile descends via normoxic Air (10m) before switching to hypoxic Tx 10/50 (60m),
        // with EAN50 and O2 as Deco gases and no Travel gas. Losing all Deco gases leaves no normoxic
        // ascent gas, so LostAllDeco must be marked Unavailable cleanly instead of failing the call.
        let mut config = default_global_settings();
        config.gas_rack.extend([
            trimix_10_50_bottom_gas(),
            ean50_deco_gas(),
            oxygen_deco_gas(),
        ]);
        let request = DivePlanRequest {
            configuration: config,
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 10.0,
                bottom_time_min: 2.0,
                gas_id: "cyl_default_01".to_string(),
                segments: Some(vec![
                    DiveProfileSegmentInput {
                        target_depth_meter: 10.0,
                        duration_min: 2.0,
                        gas_id: "cyl_default_01".to_string(),
                    },
                    DiveProfileSegmentInput {
                        target_depth_meter: 35.0,
                        duration_min: 3.0,
                        gas_id: "cyl_tx10_50".to_string(),
                    },
                ]),
            },
        };

        let result = calculate_contingencies(&request).expect("contingencies should succeed");
        let lost_all = result
            .scenarios
            .iter()
            .find(|scenario| scenario.id == "lost-all-deco")
            .expect("lost-all-deco scenario should be generated");
        match &lost_all.outcome {
            ContingencyOutcome::Unavailable { reason } => {
                assert!(
                    reason.contains("hypoxic"),
                    "expected hypoxic unavailability reason, got: {reason}"
                );
            }
            ContingencyOutcome::Calculated(_) => {
                panic!("LostAllDeco without normoxic ascent gas must be Unavailable");
            }
        }
    }

    #[test]
    fn ccr_contingencies_omit_oc_lost_gas_and_relax_bailout_floor_mod_with_warning() {
        let mut config = default_global_settings();
        config.rebreather_setup.mode = RebreatherMode::Ccr;
        config.gas_rack = vec![
            super::super::super::test_support::trimix_12_65_bottom_gas(),
            super::super::super::test_support::trimix_18_45_bailout_gas(),
            super::super::super::test_support::ean50_bailout_gas(),
        ];
        config.planner_setup.contingencies.extra_depth_meter = 10.0;

        let request = DivePlanRequest {
            configuration: config,
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 60.0,
                bottom_time_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
                segments: None,
            },
        };

        let result = calculate_contingencies(&request).expect("CCR contingencies should succeed");
        assert_eq!(result.scenarios.len(), 3, "CCR should emit overruns only");
        assert!(result
            .scenarios
            .iter()
            .all(|s| s.category == ContingencyCategory::ProfileOverrun));

        // +10m pushes 60m -> 70m, exceeding bailout Tx 18/45 MOD (65m) while staying within diluent MOD (70m)
        match &result.scenarios[1].outcome {
            ContingencyOutcome::Calculated(calc) => {
                assert!(
                    calc.mod_exceeded_warnings
                        .iter()
                        .any(|w| w.contains("Bailout floor gas")),
                    "expected bailout floor gas MOD warning, got: {:?}",
                    calc.mod_exceeded_warnings
                );
                assert!(calc.plan.bailout_plan.is_some());
            }
            ContingencyOutcome::Unavailable { reason } => {
                panic!("CCR depth overrun should still compute with bailout warning: {reason}");
            }
        }
    }

    #[test]
    fn contingency_toggles_and_error_guards_behave_as_documented() {
        // Disabling include_lost_gas suppresses all Lost Gas scenarios (including LostAllDeco)
        let mut no_lost_req = trimix_oc_request();
        no_lost_req
            .configuration
            .planner_setup
            .contingencies
            .include_lost_gas = false;
        let no_lost = calculate_contingencies(&no_lost_req).expect("overruns only");
        assert_eq!(no_lost.scenarios.len(), 3);

        // Disabling only include_lost_all_deco retains individual Lost Gas rows
        let mut no_all_req = trimix_oc_request();
        no_all_req
            .configuration
            .planner_setup
            .contingencies
            .include_lost_all_deco = false;
        let no_all = calculate_contingencies(&no_all_req).expect("individual lost gas only");
        assert_eq!(no_all.scenarios.len(), 5);
        assert!(no_all.scenarios.iter().all(|s| s.id != "lost-all-deco"));

        // Out-of-range dive_index returns error
        let base_req = trimix_oc_request();
        let rep_req = RepetitiveDivePlanRequest {
            configuration: base_req.configuration.clone(),
            dives: vec![RepetitiveDiveInput {
                surface_interval_min: None,
                dive_profile: base_req.dive_profile.clone(),
            }],
        };
        assert!(calculate_repetitive_dive_contingencies(&rep_req, 1).is_err());

        // Snapshot API rejects invalid starting CNS/OTU and corrupted snapshots
        let base_plan = calculate_plan(base_req.clone()).expect("base plan");
        let valid_snapshot = base_plan.tissue_snapshots.first().expect("start snapshot");
        assert!(
            calculate_contingencies_from_snapshot(&base_req, valid_snapshot, -1.0, 0.0).is_err()
        );
        assert!(
            calculate_contingencies_from_snapshot(&base_req, valid_snapshot, f64::NAN, 0.0)
                .is_err()
        );
        assert!(
            calculate_contingencies_from_snapshot(&base_req, valid_snapshot, 0.0, -5.0).is_err()
        );

        let mut bad_snapshot = valid_snapshot.clone();
        bad_snapshot.compartments[0].nitrogen_bar = f64::NAN;
        assert!(calculate_contingencies_from_snapshot(&base_req, &bad_snapshot, 0.0, 0.0).is_err());

        let mut short_snapshot = valid_snapshot.clone();
        short_snapshot.compartments.pop();
        assert!(
            calculate_contingencies_from_snapshot(&base_req, &short_snapshot, 0.0, 0.0).is_err()
        );
    }

    #[test]
    fn repetitive_dive_two_contingencies_carry_residual_loading_and_match_snapshot() {
        let base_req = trimix_oc_request();
        let rep_req = RepetitiveDivePlanRequest {
            configuration: base_req.configuration.clone(),
            dives: vec![
                RepetitiveDiveInput {
                    surface_interval_min: None,
                    dive_profile: base_req.dive_profile.clone(),
                },
                RepetitiveDiveInput {
                    surface_interval_min: Some(60.0),
                    dive_profile: SquareDiveProfileInput {
                        target_depth_meter: 35.0,
                        bottom_time_min: 20.0,
                        gas_id: "cyl_tx18_45".to_string(),
                        segments: None,
                    },
                },
            ],
        };

        let rep_result =
            calculate_repetitive_plan(rep_req.clone()).expect("repetitive plan should compute");
        let dive2_via_day = calculate_repetitive_dive_contingencies(&rep_req, 1)
            .expect("dive 2 contingencies via repetitive API");
        let dive2_start_snapshot = rep_result.dives[1]
            .plan
            .tissue_snapshots
            .first()
            .expect("starting snapshot");
        let dive2_via_snapshot = calculate_contingencies_from_snapshot(
            &DivePlanRequest {
                configuration: rep_req.configuration.clone(),
                dive_profile: rep_req.dives[1].dive_profile.clone(),
            },
            dive2_start_snapshot,
            rep_result.dives[1].starting_cns_percent,
            rep_result.dives[1].starting_otu,
        )
        .expect("dive 2 contingencies via snapshot");

        assert!(
            (dive2_via_day.base_tts_min - dive2_via_snapshot.base_tts_min).abs() < 1e-6,
            "snapshot path should match repetitive API"
        );
        assert!(
            dive2_via_day.base_ending_cns_percent > 0.0
                && (dive2_via_day.base_ending_cns_percent
                    - dive2_via_snapshot.base_ending_cns_percent)
                    .abs()
                    < 1e-6
        );

        let fresh_dive2 = calculate_contingencies(&DivePlanRequest {
            configuration: rep_req.configuration,
            dive_profile: rep_req.dives[1].dive_profile.clone(),
        })
        .expect("fresh dive 2 contingencies");
        assert!(
            dive2_via_day.base_tts_min >= fresh_dive2.base_tts_min,
            "repetitive Dive 2 should require at least as much TTS as a fresh dive"
        );
    }

    #[test]
    fn turn_pressure_supports_fraction_rules_and_minimum_gas_governing() {
        // 1) Start pressure only (no tank volume): Rule of Thirds governs at 2/3 start
        let mut req_thirds = DivePlanRequest {
            configuration: default_global_settings(),
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 30.0,
                bottom_time_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
                segments: None,
            },
        };
        req_thirds.configuration.gas_rack[0].start_pressure_bar = Some(200.0);
        let plan_thirds = calculate_plan(req_thirds.clone()).expect("plan thirds");
        let tp_thirds = plan_thirds
            .turn_pressure_plan
            .expect("turn pressure plan should exist");
        assert!((tp_thirds.fraction_turn_pressure_bar.unwrap() - (400.0 / 3.0)).abs() < 1e-6);
        assert!((tp_thirds.governing_turn_pressure_bar.unwrap() - (400.0 / 3.0)).abs() < 1e-6);
        assert_eq!(
            tp_thirds.governing_driver,
            Some(TurnPressureDriver::FractionRule)
        );
        assert!(tp_thirds.minimum_gas_volume_liter.is_some());
        assert!(tp_thirds.minimum_gas_pressure_bar.is_none());

        // 2) Small single 10L cylinder on deep 40m air dive with no deco gas:
        //    Minimum Gas reserve should exceed 1/3 and govern over Rule of Thirds!
        let mut req_min_gas = req_thirds.clone();
        req_min_gas.dive_profile.target_depth_meter = 40.0;
        req_min_gas.dive_profile.bottom_time_min = 25.0;
        req_min_gas.configuration.gas_rack[0].tank_volume_liter = Some(10.0);
        req_min_gas.configuration.gas_rack[0].start_pressure_bar = Some(200.0);
        let plan_mg = calculate_plan(req_min_gas.clone()).expect("plan min gas");
        let tp_mg = plan_mg.turn_pressure_plan.expect("turn pressure plan");
        assert_eq!(
            tp_mg.governing_driver,
            Some(TurnPressureDriver::MinimumGas),
            "Minimum Gas should govern over Thirds on a small 10L tank at 40m"
        );
        assert!(tp_mg.governing_turn_pressure_bar.unwrap() > 400.0 / 3.0);
        assert!(matches!(
            tp_mg.adequacy_status,
            Some(GasAdequacyStatus::BelowReserve | GasAdequacyStatus::Insufficient)
        ));

        // 3) Rule of Fourths & Sixths & MinimumGasOnly
        req_thirds.configuration.planner_setup.turn_pressure.rule = TurnPressureRule::RuleOfFourths;
        let tp_fourths = calculate_plan(req_thirds.clone())
            .expect("plan fourths")
            .turn_pressure_plan
            .expect("tp fourths");
        assert!((tp_fourths.governing_turn_pressure_bar.unwrap() - 150.0).abs() < 1e-6);

        req_thirds.configuration.planner_setup.turn_pressure.rule = TurnPressureRule::RuleOfSixths;
        let tp_sixths = calculate_plan(req_thirds.clone())
            .expect("plan sixths")
            .turn_pressure_plan
            .expect("tp sixths");
        assert!((tp_sixths.governing_turn_pressure_bar.unwrap() - (1000.0 / 6.0)).abs() < 1e-6);

        req_thirds.configuration.planner_setup.turn_pressure.rule =
            TurnPressureRule::MinimumGasOnly;
        let tp_mg_only = calculate_plan(req_thirds)
            .expect("plan mg only")
            .turn_pressure_plan
            .expect("tp mg only");
        assert!(tp_mg_only.fraction_turn_pressure_bar.is_none());
        // With 200 bar start and 50 bar floor (no tank size): (200 + 50) / 2 = 125 bar
        assert!((tp_mg_only.governing_turn_pressure_bar.unwrap() - 125.0).abs() < 1e-6);
    }

    #[test]
    fn deco_switch_reduces_minimum_gas_anchor_target_depth() {
        let mut req_no_deco = DivePlanRequest {
            configuration: default_global_settings(),
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: 40.0,
                bottom_time_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
                segments: None,
            },
        };
        req_no_deco.configuration.gas_rack[0].tank_volume_liter = Some(24.0);
        req_no_deco.configuration.gas_rack[0].start_pressure_bar = Some(200.0);

        let mut req_with_deco = req_no_deco.clone();
        req_with_deco.configuration.gas_rack.push(ean50_deco_gas());

        let tp_no_deco = calculate_plan(req_no_deco)
            .expect("no deco")
            .turn_pressure_plan
            .expect("tp");
        let tp_with_deco = calculate_plan(req_with_deco)
            .expect("with deco")
            .turn_pressure_plan
            .expect("tp");

        assert!((tp_no_deco.ascent_target_depth_meter - 0.0).abs() < 1e-6);
        assert!((tp_with_deco.ascent_target_depth_meter - 21.0).abs() < 1e-6);
        assert!(
            tp_with_deco.minimum_gas_volume_liter.unwrap()
                < tp_no_deco.minimum_gas_volume_liter.unwrap()
        );
    }
}
