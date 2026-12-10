mod direct_ascent;
mod types;

pub use types::{
    AscentSchedule, DecompressionStop, DiveProfileSegment, GasSwitchEvent, PlannedProfileAscent,
};

use super::ceiling::tissue_ceiling;
#[cfg(test)]
use super::gas::surface_air_inspired_pressures;
use super::gas::{gas_po2_at_depth_bar, modeled_inspired_inert_gas_pressures, selected_gas};
use super::helpers::{segment_duration_min, tissues_allow_depth};
use super::runtime::{self, RuntimeEvent, RuntimeProfileSegment};
use super::settings::{GasRackEntry, GasUsageType, GlobalSettings, RebreatherMode};
#[cfg(test)]
use super::tissue::surface_equilibrium;
use super::tissue::{update_constant_depth, update_modeled_linear_depth, TissueState};
use direct_ascent::direct_ascent_runtime;

const DEPTH_TOLERANCE_METER: f64 = 1e-9;
const MAX_STOP_TIME_AT_DEPTH_MIN: u32 = 720;
const MAX_TOTAL_DECOMPRESSION_STOP_TIME_MIN: u32 = 1440;

struct LoadedProfileRuntime<'a> {
    tissues: TissueState,
    final_depth_meter: f64,
    final_gas: &'a GasRackEntry,
    runtime_events: Vec<RuntimeEvent>,
}

struct GasSwitchRuntimeRecorder<'a> {
    gas_switches: &'a mut Vec<GasSwitchEvent>,
    total_gas_switch_delay_time_min: &'a mut u32,
    runtime_events: &'a mut Vec<RuntimeEvent>,
}

#[cfg(test)]
pub fn plan_square_profile_ascent(
    configuration: &GlobalSettings,
    target_depth_meter: f64,
    bottom_time_min: f64,
    gas_id: &str,
) -> Option<AscentSchedule> {
    let profile_segment = DiveProfileSegment {
        target_depth_meter,
        duration_min: bottom_time_min,
        gas_id: gas_id.to_string(),
    };

    plan_profile_ascent(configuration, &[profile_segment])
}

#[cfg(test)]
pub fn plan_profile_ascent(
    configuration: &GlobalSettings,
    segments: &[DiveProfileSegment],
) -> Option<AscentSchedule> {
    plan_profile_ascent_with_runtime(configuration, segments)
        .map(|planned_ascent| planned_ascent.ascent_schedule)
}

#[cfg(test)]
pub fn plan_profile_ascent_with_runtime(
    configuration: &GlobalSettings,
    segments: &[DiveProfileSegment],
) -> Option<PlannedProfileAscent> {
    let surface_inspired = surface_air_inspired_pressures(&configuration.environment);
    plan_profile_ascent_from_tissues_with_runtime(
        configuration,
        segments,
        surface_equilibrium(surface_inspired),
    )
}

pub(crate) fn plan_profile_ascent_from_tissues_with_runtime(
    configuration: &GlobalSettings,
    segments: &[DiveProfileSegment],
    initial_tissues: TissueState,
) -> Option<PlannedProfileAscent> {
    let loaded_profile =
        load_profile_runtime_from_tissues(configuration, segments, initial_tissues)?;

    plan_ascent_from_tissues_with_runtime(
        loaded_profile.tissues,
        loaded_profile.final_depth_meter,
        loaded_profile.final_gas,
        configuration,
        loaded_profile.runtime_events,
    )
}

pub(crate) fn plan_ascent_from_tissues(
    initial_tissues: TissueState,
    initial_depth_meter: f64,
    initial_gas: &GasRackEntry,
    configuration: &GlobalSettings,
) -> Option<PlannedProfileAscent> {
    plan_ascent_from_tissues_with_runtime(
        initial_tissues,
        initial_depth_meter,
        initial_gas,
        configuration,
        Vec::new(),
    )
}

fn plan_ascent_from_tissues_with_runtime(
    initial_tissues: TissueState,
    initial_depth_meter: f64,
    initial_gas: &GasRackEntry,
    configuration: &GlobalSettings,
    runtime_events: Vec<RuntimeEvent>,
) -> Option<PlannedProfileAscent> {
    if let Some(direct_ascent) = direct_ascent_runtime(
        initial_tissues,
        initial_depth_meter,
        initial_gas,
        configuration,
    ) {
        let mut runtime_events = runtime_events;
        runtime_events.extend(direct_ascent.runtime_events);

        return Some(PlannedProfileAscent {
            ascent_schedule: AscentSchedule {
                requires_decompression: false,
                decompression_stops: Vec::new(),
                gas_switches: Vec::new(),
                total_decompression_stop_time_min: 0,
                total_gas_switch_delay_time_min: 0,
                total_ascent_time_min: direct_ascent.total_ascent_time_min,
                final_depth_meter: 0.0,
            },
            runtime_timeline: runtime_events,
        });
    }

    staged_decompression_ascent(
        initial_tissues,
        initial_depth_meter,
        initial_gas,
        configuration,
        runtime_events,
    )
}

#[cfg(test)]
fn load_profile_tissues<'a>(
    configuration: &'a GlobalSettings,
    segments: &[DiveProfileSegment],
) -> Option<(TissueState, f64, &'a GasRackEntry)> {
    let loaded_profile = load_profile_runtime(configuration, segments)?;

    Some((
        loaded_profile.tissues,
        loaded_profile.final_depth_meter,
        loaded_profile.final_gas,
    ))
}

#[cfg(test)]
fn load_profile_runtime<'a>(
    configuration: &'a GlobalSettings,
    segments: &[DiveProfileSegment],
) -> Option<LoadedProfileRuntime<'a>> {
    let surface_inspired = surface_air_inspired_pressures(&configuration.environment);
    load_profile_runtime_from_tissues(
        configuration,
        segments,
        surface_equilibrium(surface_inspired),
    )
}

fn load_profile_runtime_from_tissues<'a>(
    configuration: &'a GlobalSettings,
    segments: &[DiveProfileSegment],
    initial_tissues: TissueState,
) -> Option<LoadedProfileRuntime<'a>> {
    let runtime_segments = segments
        .iter()
        .map(|segment| RuntimeProfileSegment {
            target_depth_meter: segment.target_depth_meter,
            duration_min: segment.duration_min,
            gas_id: segment.gas_id.clone(),
        })
        .collect::<Vec<_>>();
    let profile_runtime = runtime::build_profile_runtime_from_tissues(
        configuration,
        &runtime_segments,
        initial_tissues,
    )?;
    let tissues = runtime::apply_profile_runtime_from_tissues(
        configuration,
        &profile_runtime,
        initial_tissues,
    )?;
    let final_gas = selected_gas(configuration, &profile_runtime.final_gas_id)?;

    Some(LoadedProfileRuntime {
        tissues,
        final_depth_meter: profile_runtime.final_depth_meter,
        final_gas,
        runtime_events: profile_runtime.events,
    })
}

fn staged_decompression_ascent(
    initial_tissues: TissueState,
    target_depth_meter: f64,
    bottom_gas: &GasRackEntry,
    configuration: &GlobalSettings,
    mut runtime_events: Vec<RuntimeEvent>,
) -> Option<PlannedProfileAscent> {
    let mut first_stop_depth_meter =
        first_decompression_stop_depth(&initial_tissues, target_depth_meter, configuration);
    let first_stop_ascent = loop {
        if let Some(ascent) = ascend_to_first_stop(
            initial_tissues,
            target_depth_meter,
            first_stop_depth_meter,
            bottom_gas,
            configuration,
        ) {
            break ascent;
        }

        if first_stop_depth_meter >= target_depth_meter {
            return None;
        }

        first_stop_depth_meter = (first_stop_depth_meter + configuration.rates.stop_interval_meter)
            .min(target_depth_meter);
    };
    let mut current_depth_meter = first_stop_depth_meter;
    let mut total_ascent_travel_time_min = first_stop_ascent.ascent_time_min;
    let mut total_decompression_stop_time_min = 0;
    let mut total_gas_switch_delay_time_min = first_stop_ascent.total_gas_switch_delay_time_min;
    let mut gas_switches = first_stop_ascent.gas_switches;
    let mut decompression_stops = Vec::new();
    let mut current_gas = first_stop_ascent.final_gas;
    let mut tissues = first_stop_ascent.tissues;

    runtime_events.extend(first_stop_ascent.events);

    if !configuration.rates.gas_switch_at_deco_stops {
        (tissues, current_gas) = apply_gas_switch_delay(
            tissues,
            current_gas,
            bottom_gas,
            current_depth_meter,
            configuration,
            &mut GasSwitchRuntimeRecorder {
                gas_switches: &mut gas_switches,
                total_gas_switch_delay_time_min: &mut total_gas_switch_delay_time_min,
                runtime_events: &mut runtime_events,
            },
        );
    }

    while current_depth_meter > 0.0 {
        let next_depth_meter = next_stop_depth(current_depth_meter, configuration);
        if configuration.rates.gas_switch_at_deco_stops
            && gas_po2_at_depth_bar(next_depth_meter, &configuration.environment, current_gas)
                + 1e-9
                < configuration.gas_thresholds.po2_min_bar
        {
            (tissues, current_gas) = apply_gas_switch_delay(
                tissues,
                current_gas,
                bottom_gas,
                current_depth_meter,
                configuration,
                &mut GasSwitchRuntimeRecorder {
                    gas_switches: &mut gas_switches,
                    total_gas_switch_delay_time_min: &mut total_gas_switch_delay_time_min,
                    runtime_events: &mut runtime_events,
                },
            );
        }
        let mut stop_duration_min = 0;
        let tissues_after_ascent = loop {
            let candidate_tissues = ascend_between_stops(
                tissues,
                current_depth_meter,
                next_depth_meter,
                current_gas,
                configuration,
            );
            let next_gradient_factor =
                gradient_factor_at_depth(next_depth_meter, first_stop_depth_meter, configuration);

            if tissues_allow_depth(
                &candidate_tissues,
                next_depth_meter,
                next_gradient_factor,
                &configuration.environment,
            ) {
                break candidate_tissues;
            }

            if stop_duration_min >= MAX_STOP_TIME_AT_DEPTH_MIN
                || total_decompression_stop_time_min >= MAX_TOTAL_DECOMPRESSION_STOP_TIME_MIN
            {
                return None;
            }

            if configuration.rates.gas_switch_at_deco_stops && stop_duration_min == 0 {
                (tissues, current_gas) = apply_gas_switch_delay(
                    tissues,
                    current_gas,
                    bottom_gas,
                    current_depth_meter,
                    configuration,
                    &mut GasSwitchRuntimeRecorder {
                        gas_switches: &mut gas_switches,
                        total_gas_switch_delay_time_min: &mut total_gas_switch_delay_time_min,
                        runtime_events: &mut runtime_events,
                    },
                );
            }

            let stop_inspired = modeled_inspired_inert_gas_pressures(
                configuration,
                current_gas,
                current_depth_meter,
            );
            tissues = update_constant_depth(tissues, stop_inspired, 1.0);
            stop_duration_min += 1;
            total_decompression_stop_time_min += 1;
        };

        if stop_duration_min > 0 {
            decompression_stops.push(DecompressionStop {
                depth_meter: current_depth_meter,
                duration_min: stop_duration_min,
                gas_id: current_gas.id.clone(),
            });
            runtime_events.push(RuntimeEvent::DecoStopHold {
                depth_meter: current_depth_meter,
                duration_min: stop_duration_min,
                gas_id: current_gas.id.clone(),
            });
        }

        let ascent_segment_duration_min =
            ascent_segment_duration_min(current_depth_meter, next_depth_meter, configuration);
        total_ascent_travel_time_min += ascent_segment_duration_min;
        runtime_events.push(RuntimeEvent::Ascent {
            start_depth_meter: current_depth_meter,
            end_depth_meter: next_depth_meter,
            duration_min: ascent_segment_duration_min,
            gas_id: current_gas.id.clone(),
        });
        tissues = tissues_after_ascent;
        current_depth_meter = next_depth_meter;

        if !configuration.rates.gas_switch_at_deco_stops {
            (tissues, current_gas) = apply_gas_switch_delay(
                tissues,
                current_gas,
                bottom_gas,
                current_depth_meter,
                configuration,
                &mut GasSwitchRuntimeRecorder {
                    gas_switches: &mut gas_switches,
                    total_gas_switch_delay_time_min: &mut total_gas_switch_delay_time_min,
                    runtime_events: &mut runtime_events,
                },
            );
        }
    }

    Some(PlannedProfileAscent {
        ascent_schedule: AscentSchedule {
            requires_decompression: true,
            decompression_stops,
            gas_switches,
            total_decompression_stop_time_min,
            total_gas_switch_delay_time_min,
            total_ascent_time_min: total_ascent_travel_time_min
                + f64::from(total_decompression_stop_time_min)
                + f64::from(total_gas_switch_delay_time_min),
            final_depth_meter: 0.0,
        },
        runtime_timeline: runtime_events,
    })
}

fn first_decompression_stop_depth(
    tissues: &TissueState,
    target_depth_meter: f64,
    configuration: &GlobalSettings,
) -> f64 {
    let ceiling = tissue_ceiling(
        tissues,
        configuration.environment.surface_pressure_bar,
        configuration.environment.water_density_kg_l,
        configuration.conservatism.gf_low,
    );

    if ceiling.depth_meter <= DEPTH_TOLERANCE_METER {
        return 0.0;
    }

    ceil_to_stop_depth(
        ceiling
            .depth_meter
            .max(configuration.rates.last_stop_depth_meter),
        configuration.rates.stop_interval_meter,
    )
    .min(target_depth_meter)
}

struct FirstStopAscent<'a> {
    tissues: TissueState,
    ascent_time_min: f64,
    final_gas: &'a GasRackEntry,
    events: Vec<RuntimeEvent>,
    gas_switches: Vec<GasSwitchEvent>,
    total_gas_switch_delay_time_min: u32,
}

fn ascend_to_first_stop<'a>(
    initial_tissues: TissueState,
    target_depth_meter: f64,
    first_stop_depth_meter: f64,
    bottom_gas: &'a GasRackEntry,
    configuration: &'a GlobalSettings,
) -> Option<FirstStopAscent<'a>> {
    if first_stop_depth_meter > target_depth_meter {
        return None;
    }

    if (target_depth_meter - first_stop_depth_meter).abs() <= DEPTH_TOLERANCE_METER {
        return Some(FirstStopAscent {
            tissues: initial_tissues,
            ascent_time_min: 0.0,
            final_gas: bottom_gas,
            events: Vec::new(),
            gas_switches: Vec::new(),
            total_gas_switch_delay_time_min: 0,
        });
    }

    let intermediate_switches = ascent_switch_depths_between(
        configuration,
        bottom_gas,
        target_depth_meter,
        first_stop_depth_meter,
    );

    let mut waypoints = Vec::with_capacity(intermediate_switches.len() + 2);
    waypoints.push(target_depth_meter);
    waypoints.extend(intermediate_switches);
    waypoints.push(first_stop_depth_meter);

    let mut current_gas = bottom_gas;
    let mut tissues = initial_tissues;
    let mut ascent_time_min = 0.0;
    let mut events = Vec::new();
    let mut gas_switches = Vec::new();
    let mut total_gas_switch_delay_time_min = 0;

    for interval in waypoints.windows(2) {
        let leg_start = interval[0];
        let leg_end = interval[1];
        let leg_duration = segment_duration_min(
            leg_start - leg_end,
            configuration
                .rates
                .ascent_profile
                .bottom_to_first_stop_meter_per_min,
        );
        tissues = update_modeled_linear_depth(
            tissues,
            configuration,
            current_gas,
            leg_start,
            leg_end,
            leg_duration,
        );
        ascent_time_min += leg_duration;
        events.push(RuntimeEvent::Ascent {
            start_depth_meter: leg_start,
            end_depth_meter: leg_end,
            duration_min: leg_duration,
            gas_id: current_gas.id.clone(),
        });

        if !tissues_allow_depth(
            &tissues,
            leg_end,
            configuration.conservatism.gf_low,
            &configuration.environment,
        ) {
            return None;
        }

        if leg_end > first_stop_depth_meter + DEPTH_TOLERANCE_METER {
            let next_gas = active_ascent_gas(configuration, bottom_gas, leg_end);
            if next_gas.id != current_gas.id {
                let delay_min = if configuration.rates.gas_switch_at_deco_stops {
                    0
                } else {
                    configuration.rates.gas_switch_delay_min
                };
                if delay_min > 0 {
                    let inspired =
                        modeled_inspired_inert_gas_pressures(configuration, next_gas, leg_end);
                    tissues = update_constant_depth(tissues, inspired, f64::from(delay_min));
                    total_gas_switch_delay_time_min += delay_min;
                    events.push(RuntimeEvent::GasSwitchDelay {
                        depth_meter: leg_end,
                        duration_min: delay_min,
                        gas_id: next_gas.id.clone(),
                    });
                }
                gas_switches.push(GasSwitchEvent {
                    depth_meter: leg_end,
                    from_gas_id: current_gas.id.clone(),
                    to_gas_id: next_gas.id.clone(),
                    delay_min,
                });
                events.push(RuntimeEvent::GasSwitch {
                    depth_meter: leg_end,
                    from_gas_id: current_gas.id.clone(),
                    to_gas_id: next_gas.id.clone(),
                });
                current_gas = next_gas;
            }
        }
    }

    Some(FirstStopAscent {
        tissues,
        ascent_time_min,
        final_gas: current_gas,
        events,
        gas_switches,
        total_gas_switch_delay_time_min,
    })
}

fn ascent_switch_depths_between(
    configuration: &GlobalSettings,
    bottom_gas: &GasRackEntry,
    from_depth_meter: f64,
    to_depth_meter: f64,
) -> Vec<f64> {
    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return Vec::new();
    }
    let shallow = from_depth_meter.min(to_depth_meter);
    let deep = from_depth_meter.max(to_depth_meter);
    let mut depths = Vec::new();
    for gas in &configuration.gas_rack {
        let is_eligible_role = match gas.usage_type {
            GasUsageType::Deco => true,
            GasUsageType::Travel => {
                gas.f_o2 > bottom_gas.f_o2 + 1e-9
                    && (gas_po2_at_depth_bar(0.0, &configuration.environment, bottom_gas) + 1e-9
                        < configuration.gas_thresholds.po2_min_bar
                        || bottom_gas.f_he > 1e-9)
            }
            GasUsageType::Bottom => false,
        };
        if !is_eligible_role {
            continue;
        }
        let switch_depth = gas.switch_depth_meter.min(gas.max_operating_depth_meter);
        if switch_depth > shallow + DEPTH_TOLERANCE_METER
            && switch_depth < deep - DEPTH_TOLERANCE_METER
        {
            depths.push(switch_depth);
        }
    }
    depths.sort_by(|a, b| b.total_cmp(a));
    depths.dedup_by(|a, b| (*a - *b).abs() <= DEPTH_TOLERANCE_METER);
    depths
}

fn ascend_between_stops(
    initial_tissues: TissueState,
    current_depth_meter: f64,
    next_depth_meter: f64,
    gas: &GasRackEntry,
    configuration: &GlobalSettings,
) -> TissueState {
    let segment_duration_min =
        ascent_segment_duration_min(current_depth_meter, next_depth_meter, configuration);
    update_modeled_linear_depth(
        initial_tissues,
        configuration,
        gas,
        current_depth_meter,
        next_depth_meter,
        segment_duration_min,
    )
}

fn ascent_segment_duration_min(
    current_depth_meter: f64,
    next_depth_meter: f64,
    configuration: &GlobalSettings,
) -> f64 {
    let rate_meter_per_min = if next_depth_meter == 0.0 {
        configuration
            .rates
            .ascent_profile
            .last_stop_to_surface_meter_per_min
    } else {
        configuration
            .rates
            .ascent_profile
            .between_stops_meter_per_min
    };

    segment_duration_min(current_depth_meter - next_depth_meter, rate_meter_per_min)
}

fn next_stop_depth(current_depth_meter: f64, configuration: &GlobalSettings) -> f64 {
    let last_stop_depth_meter = configuration.rates.last_stop_depth_meter;

    if current_depth_meter <= last_stop_depth_meter + DEPTH_TOLERANCE_METER {
        return 0.0;
    }

    (current_depth_meter - configuration.rates.stop_interval_meter).max(last_stop_depth_meter)
}

fn apply_gas_switch_delay<'a>(
    tissues: TissueState,
    current_gas: &'a GasRackEntry,
    bottom_gas: &'a GasRackEntry,
    depth_meter: f64,
    configuration: &'a GlobalSettings,
    recorder: &mut GasSwitchRuntimeRecorder<'_>,
) -> (TissueState, &'a GasRackEntry) {
    if depth_meter <= 0.0 {
        return (tissues, current_gas);
    }

    let next_gas = active_ascent_gas(configuration, bottom_gas, depth_meter);

    if next_gas.id == current_gas.id {
        return (tissues, current_gas);
    }

    let delay_min = if configuration.rates.gas_switch_at_deco_stops {
        0
    } else {
        configuration.rates.gas_switch_delay_min
    };
    let delayed_tissues = if delay_min == 0 {
        tissues
    } else {
        let inspired = modeled_inspired_inert_gas_pressures(configuration, next_gas, depth_meter);

        update_constant_depth(tissues, inspired, f64::from(delay_min))
    };

    recorder.gas_switches.push(GasSwitchEvent {
        depth_meter,
        from_gas_id: current_gas.id.clone(),
        to_gas_id: next_gas.id.clone(),
        delay_min,
    });
    recorder.runtime_events.push(RuntimeEvent::GasSwitch {
        depth_meter,
        from_gas_id: current_gas.id.clone(),
        to_gas_id: next_gas.id.clone(),
    });

    if delay_min > 0 {
        recorder.runtime_events.push(RuntimeEvent::GasSwitchDelay {
            depth_meter,
            duration_min: delay_min,
            gas_id: next_gas.id.clone(),
        });
    }

    *recorder.total_gas_switch_delay_time_min += delay_min;

    (delayed_tissues, next_gas)
}

fn active_ascent_gas<'a>(
    configuration: &'a GlobalSettings,
    bottom_gas: &'a GasRackEntry,
    depth_meter: f64,
) -> &'a GasRackEntry {
    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return bottom_gas;
    }

    let mut selected_ascent_gas: Option<&GasRackEntry> = None;

    for gas in &configuration.gas_rack {
        let is_eligible_role = match gas.usage_type {
            GasUsageType::Deco => true,
            GasUsageType::Travel => {
                gas.f_o2 > bottom_gas.f_o2 + 1e-9
                    && (gas_po2_at_depth_bar(0.0, &configuration.environment, bottom_gas) + 1e-9
                        < configuration.gas_thresholds.po2_min_bar
                        || bottom_gas.f_he > 1e-9)
            }
            GasUsageType::Bottom => false,
        };

        if !is_eligible_role {
            continue;
        }

        if depth_meter > gas.switch_depth_meter + DEPTH_TOLERANCE_METER
            || depth_meter > gas.max_operating_depth_meter + DEPTH_TOLERANCE_METER
        {
            continue;
        }

        if gas_po2_at_depth_bar(depth_meter, &configuration.environment, gas) + 1e-9
            < configuration.gas_thresholds.po2_min_bar
        {
            continue;
        }

        if match selected_ascent_gas {
            Some(selected) => is_preferred_ascent_gas(gas, selected),
            None => true,
        } {
            selected_ascent_gas = Some(gas);
        }
    }

    selected_ascent_gas.unwrap_or(bottom_gas)
}

fn is_preferred_ascent_gas(candidate: &GasRackEntry, selected: &GasRackEntry) -> bool {
    candidate.f_o2 > selected.f_o2 + f64::EPSILON
        || ((candidate.f_o2 - selected.f_o2).abs() <= f64::EPSILON
            && candidate.switch_depth_meter > selected.switch_depth_meter)
}

fn gradient_factor_at_depth(
    depth_meter: f64,
    first_stop_depth_meter: f64,
    configuration: &GlobalSettings,
) -> f64 {
    if first_stop_depth_meter <= DEPTH_TOLERANCE_METER {
        return configuration.conservatism.gf_high;
    }

    let depth_fraction = (depth_meter / first_stop_depth_meter).clamp(0.0, 1.0);

    configuration.conservatism.gf_high
        - ((configuration.conservatism.gf_high - configuration.conservatism.gf_low)
            * depth_fraction)
}

fn ceil_to_stop_depth(depth_meter: f64, stop_interval_meter: f64) -> f64 {
    round_depth_meter((depth_meter / stop_interval_meter).ceil() * stop_interval_meter)
}

fn round_depth_meter(depth_meter: f64) -> f64 {
    (depth_meter * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::super::settings::*;
    use super::super::test_support::{
        default_configuration, ean32_travel_gas, ean50_deco_gas, oxygen_deco_gas,
    };
    use super::*;

    fn configuration_with_ean50() -> GlobalSettings {
        let mut configuration = default_configuration();
        configuration.gas_rack.push(ean50_deco_gas());
        configuration
    }

    fn configuration_with_ean50_and_oxygen() -> GlobalSettings {
        let mut configuration = configuration_with_ean50();
        configuration.gas_rack.push(oxygen_deco_gas());
        configuration
    }

    fn configuration_with_ean32_travel() -> GlobalSettings {
        let mut configuration = default_configuration();
        configuration.gas_rack.push(ean32_travel_gas());
        configuration
    }

    fn schedule(target_depth_meter: f64, bottom_time_min: f64) -> AscentSchedule {
        plan_square_profile_ascent(
            &default_configuration(),
            target_depth_meter,
            bottom_time_min,
            "cyl_default_01",
        )
        .expect("schedule should be calculated")
    }

    fn profile_schedule(segments: Vec<DiveProfileSegment>) -> AscentSchedule {
        plan_profile_ascent(&default_configuration(), &segments)
            .expect("schedule should be calculated")
    }

    fn runtime_segment(
        target_depth_meter: f64,
        duration_min: f64,
        gas_id: &str,
    ) -> RuntimeProfileSegment {
        RuntimeProfileSegment {
            target_depth_meter,
            duration_min,
            gas_id: gas_id.to_string(),
        }
    }

    #[test]
    fn direct_ascent_profile_has_no_decompression_stops_inside_ndl() {
        let schedule = schedule(30.0, 5.0);

        assert!(!schedule.requires_decompression);
        assert!(schedule.decompression_stops.is_empty());
        assert!(schedule.gas_switches.is_empty());
        assert_eq!(schedule.total_decompression_stop_time_min, 0);
        assert_eq!(schedule.total_gas_switch_delay_time_min, 0);
        assert!(schedule.total_ascent_time_min > 0.0);
        assert_eq!(schedule.final_depth_meter, 0.0);
    }

    #[test]
    fn over_ndl_profile_generates_stop_schedule() {
        let schedule = schedule(30.0, 20.0);

        assert!(schedule.requires_decompression);
        assert!(!schedule.decompression_stops.is_empty());
        assert!(schedule.gas_switches.is_empty());
        assert!(schedule.total_decompression_stop_time_min > 0);
        assert_eq!(schedule.total_gas_switch_delay_time_min, 0);
        assert!(
            schedule.total_ascent_time_min > f64::from(schedule.total_decompression_stop_time_min)
        );
        assert_eq!(schedule.final_depth_meter, 0.0);
    }

    #[test]
    fn single_profile_segment_matches_square_profile_schedule() {
        let square_schedule = schedule(30.0, 20.0);
        let segment_schedule = profile_schedule(vec![DiveProfileSegment {
            target_depth_meter: 30.0,
            duration_min: 20.0,
            gas_id: "cyl_default_01".to_string(),
        }]);

        assert_eq!(segment_schedule, square_schedule);
    }

    #[test]
    fn single_segment_profile_runtime_contains_descent_and_constant_depth_events() {
        let profile_runtime = runtime::build_profile_runtime(
            &default_configuration(),
            &[runtime_segment(30.0, 20.0, "cyl_default_01")],
        )
        .expect("profile runtime should build");

        assert_eq!(profile_runtime.initial_gas_id, "cyl_default_01");
        assert_eq!(profile_runtime.final_gas_id, "cyl_default_01");
        assert_eq!(profile_runtime.final_depth_meter, 30.0);
        assert_eq!(
            profile_runtime.events,
            vec![
                RuntimeEvent::Descent {
                    start_depth_meter: 0.0,
                    end_depth_meter: 30.0,
                    duration_min: 30.0 / 18.0,
                    gas_id: "cyl_default_01".to_string(),
                },
                RuntimeEvent::ConstantDepthSegment {
                    depth_meter: 30.0,
                    duration_min: 20.0 - (30.0 / 18.0),
                    gas_id: "cyl_default_01".to_string(),
                },
            ]
        );
    }

    #[test]
    fn multi_segment_profile_loads_tissues_before_final_ascent() {
        let schedule = profile_schedule(vec![
            DiveProfileSegment {
                target_depth_meter: 30.0,
                duration_min: 10.0,
                gas_id: "cyl_default_01".to_string(),
            },
            DiveProfileSegment {
                target_depth_meter: 18.0,
                duration_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
            },
        ]);

        assert_eq!(schedule.final_depth_meter, 0.0);
        assert!(schedule.total_ascent_time_min > 0.0);
    }

    #[test]
    fn multi_segment_profile_runtime_contains_profile_transition_events() {
        let profile_runtime = runtime::build_profile_runtime(
            &default_configuration(),
            &[
                runtime_segment(30.0, 10.0, "cyl_default_01"),
                runtime_segment(18.0, 20.0, "cyl_default_01"),
            ],
        )
        .expect("profile runtime should build");

        assert_eq!(
            profile_runtime
                .events
                .iter()
                .map(RuntimeEvent::kind)
                .collect::<Vec<_>>(),
            vec![
                runtime::RuntimeEventKind::Descent,
                runtime::RuntimeEventKind::ConstantDepthSegment,
                runtime::RuntimeEventKind::ProfileTransition,
                runtime::RuntimeEventKind::ConstantDepthSegment,
            ]
        );
        assert_eq!(
            profile_runtime.events[2],
            RuntimeEvent::ProfileTransition {
                start_depth_meter: 30.0,
                end_depth_meter: 18.0,
                duration_min: 1.2,
                gas_id: "cyl_default_01".to_string(),
            }
        );
    }

    #[test]
    fn eligible_travel_gas_is_used_for_profile_transitions() {
        let configuration = configuration_with_ean32_travel();
        let destination_gas =
            selected_gas(&configuration, "cyl_default_01").expect("destination gas should exist");

        assert_eq!(
            runtime::active_profile_transition_gas(&configuration, 0.0, 30.0, destination_gas).id,
            "ean32_travel"
        );
        assert_eq!(
            runtime::active_profile_transition_gas(&configuration, 30.0, 18.0, destination_gas).id,
            "ean32_travel"
        );
    }

    #[test]
    fn travel_gas_runtime_events_record_profile_transition_gas_switches() {
        let profile_runtime = runtime::build_profile_runtime(
            &configuration_with_ean32_travel(),
            &[
                runtime_segment(30.0, 10.0, "cyl_default_01"),
                runtime_segment(18.0, 20.0, "cyl_default_01"),
            ],
        )
        .expect("profile runtime should build");

        assert_eq!(
            profile_runtime
                .events
                .iter()
                .map(RuntimeEvent::kind)
                .collect::<Vec<_>>(),
            vec![
                runtime::RuntimeEventKind::GasSwitch,
                runtime::RuntimeEventKind::Descent,
                runtime::RuntimeEventKind::GasSwitch,
                runtime::RuntimeEventKind::ConstantDepthSegment,
                runtime::RuntimeEventKind::GasSwitch,
                runtime::RuntimeEventKind::ProfileTransition,
                runtime::RuntimeEventKind::GasSwitch,
                runtime::RuntimeEventKind::ConstantDepthSegment,
            ]
        );
        assert_eq!(
            profile_runtime.events[1],
            RuntimeEvent::Descent {
                start_depth_meter: 0.0,
                end_depth_meter: 30.0,
                duration_min: 30.0 / 18.0,
                gas_id: "ean32_travel".to_string(),
            }
        );
        assert_eq!(
            profile_runtime.events[3],
            RuntimeEvent::ConstantDepthSegment {
                depth_meter: 30.0,
                duration_min: 10.0 - (30.0 / 18.0),
                gas_id: "cyl_default_01".to_string(),
            }
        );
        assert_eq!(
            profile_runtime.events[5],
            RuntimeEvent::ProfileTransition {
                start_depth_meter: 30.0,
                end_depth_meter: 18.0,
                duration_min: 1.2,
                gas_id: "ean32_travel".to_string(),
            }
        );
    }

    #[test]
    fn profile_transition_gas_falls_back_when_travel_gas_does_not_cover_depth() {
        let configuration = configuration_with_ean32_travel();
        let destination_gas =
            selected_gas(&configuration, "cyl_default_01").expect("destination gas should exist");

        assert_eq!(
            runtime::active_profile_transition_gas(&configuration, 36.0, 30.0, destination_gas).id,
            "cyl_default_01"
        );
    }

    #[test]
    fn travel_gas_changes_profile_transition_tissue_loading() {
        let segments = vec![
            DiveProfileSegment {
                target_depth_meter: 30.0,
                duration_min: 10.0,
                gas_id: "cyl_default_01".to_string(),
            },
            DiveProfileSegment {
                target_depth_meter: 18.0,
                duration_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
            },
        ];
        let (air_tissues, _, _) = load_profile_tissues(&default_configuration(), &segments)
            .expect("profile should load without travel gas");
        let (travel_tissues, _, _) =
            load_profile_tissues(&configuration_with_ean32_travel(), &segments)
                .expect("profile should load with travel gas");

        assert!(
            travel_tissues.compartments[0].nitrogen_bar < air_tissues.compartments[0].nitrogen_bar
        );
    }

    #[test]
    fn direct_ascent_runtime_events_are_kept_with_the_planned_ascent() {
        let planned_ascent = plan_profile_ascent_with_runtime(
            &default_configuration(),
            &[DiveProfileSegment {
                target_depth_meter: 30.0,
                duration_min: 5.0,
                gas_id: "cyl_default_01".to_string(),
            }],
        )
        .expect("planned ascent should be calculated");

        assert!(!planned_ascent.ascent_schedule.requires_decompression);
        assert!(planned_ascent
            .runtime_timeline
            .iter()
            .any(|event| event.kind() == runtime::RuntimeEventKind::Ascent));
        assert!(matches!(
            planned_ascent.runtime_timeline.first(),
            Some(RuntimeEvent::Descent { .. })
        ));
    }

    #[test]
    fn stop_depths_align_to_interval_and_stop_times_are_whole_minutes() {
        let schedule = schedule(45.0, 25.0);

        assert!(schedule.requires_decompression);
        assert!(schedule.decompression_stops.iter().all(|stop| {
            let interval_multiple = stop.depth_meter / 3.0;

            (interval_multiple.round() - interval_multiple).abs() < 1e-9 && stop.duration_min > 0
        }));
    }

    #[test]
    fn configured_stop_interval_controls_stop_spacing() {
        let mut configuration = default_configuration();
        configuration.rates.stop_interval_meter = 6.0;

        let schedule = plan_square_profile_ascent(&configuration, 45.0, 25.0, "cyl_default_01")
            .expect("schedule should be calculated");

        assert!(schedule.requires_decompression);
        assert!(!schedule.decompression_stops.is_empty());
        assert!(schedule.decompression_stops.iter().all(|stop| {
            let interval_multiple = stop.depth_meter / 6.0;
            (interval_multiple.round() - interval_multiple).abs() < 1e-9
        }));
    }

    #[test]
    fn longer_profile_requires_equal_or_more_stop_time() {
        let shorter_schedule = schedule(30.0, 20.0);
        let longer_schedule = schedule(30.0, 30.0);

        assert!(
            longer_schedule.total_decompression_stop_time_min
                >= shorter_schedule.total_decompression_stop_time_min
        );
    }

    #[test]
    fn deeper_profile_requires_equal_or_more_stop_time() {
        let shallower_schedule = schedule(30.0, 20.0);
        let deeper_schedule = schedule(40.0, 20.0);

        assert!(
            deeper_schedule.total_decompression_stop_time_min
                >= shallower_schedule.total_decompression_stop_time_min
        );
    }

    #[test]
    fn configured_last_stop_depth_controls_shallowest_stop() {
        let mut configuration = default_configuration();
        configuration.rates.last_stop_depth_meter = 3.0;

        let schedule = plan_square_profile_ascent(&configuration, 30.0, 20.0, "cyl_default_01")
            .expect("schedule should be calculated");

        assert!(schedule
            .decompression_stops
            .iter()
            .any(|stop| stop.depth_meter == 3.0));
    }

    #[test]
    fn switches_to_eligible_deco_gas_at_configured_switch_depth() {
        let configuration = configuration_with_ean50();
        let bottom_gas =
            selected_gas(&configuration, "cyl_default_01").expect("bottom gas should exist");

        assert_eq!(
            active_ascent_gas(&configuration, bottom_gas, 24.0).id,
            "cyl_default_01"
        );
        assert_eq!(
            active_ascent_gas(&configuration, bottom_gas, 21.0).id,
            "ean50_deco"
        );
        assert_eq!(
            active_ascent_gas(&configuration, bottom_gas, 6.0).id,
            "ean50_deco"
        );
    }

    #[test]
    fn switches_to_oxygen_deco_gas_at_six_meter_stop_when_configured() {
        let configuration = configuration_with_ean50_and_oxygen();
        let bottom_gas =
            selected_gas(&configuration, "cyl_default_01").expect("bottom gas should exist");

        assert_eq!(
            active_ascent_gas(&configuration, bottom_gas, 21.0).id,
            "ean50_deco"
        );
        assert_eq!(
            active_ascent_gas(&configuration, bottom_gas, 6.0).id,
            "oxygen_deco"
        );

        let planned_ascent = plan_profile_ascent_with_runtime(
            &configuration,
            &[DiveProfileSegment {
                target_depth_meter: 45.0,
                duration_min: 30.0,
                gas_id: "cyl_default_01".to_string(),
            }],
        )
        .expect("planned ascent should be calculated");

        assert!(planned_ascent
            .ascent_schedule
            .gas_switches
            .iter()
            .any(|switch| switch.depth_meter == 6.0
                && switch.from_gas_id == "ean50_deco"
                && switch.to_gas_id == "oxygen_deco"));
        assert!(planned_ascent
            .ascent_schedule
            .decompression_stops
            .iter()
            .any(|stop| stop.depth_meter == 6.0 && stop.gas_id == "oxygen_deco"));
        assert!(planned_ascent.runtime_timeline.iter().any(|event| matches!(
            event,
            RuntimeEvent::GasSwitch {
                depth_meter,
                from_gas_id,
                to_gas_id
            } if *depth_meter == 6.0
                && from_gas_id == "ean50_deco"
                && to_gas_id == "oxygen_deco"
        )));
    }

    #[test]
    fn ccr_ascent_does_not_auto_switch_to_deco_gases() {
        let mut configuration = configuration_with_ean50_and_oxygen();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        let bottom_gas =
            selected_gas(&configuration, "cyl_default_01").expect("bottom gas should exist");

        assert_eq!(
            active_ascent_gas(&configuration, bottom_gas, 21.0).id,
            "cyl_default_01"
        );
        assert_eq!(
            active_ascent_gas(&configuration, bottom_gas, 6.0).id,
            "cyl_default_01"
        );

        let planned_ascent = plan_profile_ascent_with_runtime(
            &configuration,
            &[DiveProfileSegment {
                target_depth_meter: 45.0,
                duration_min: 30.0,
                gas_id: "cyl_default_01".to_string(),
            }],
        )
        .expect("planned CCR ascent should be calculated");

        assert!(planned_ascent.ascent_schedule.gas_switches.is_empty());
        assert!(planned_ascent
            .ascent_schedule
            .decompression_stops
            .iter()
            .all(|stop| stop.gas_id == "cyl_default_01"));
        assert!(!planned_ascent
            .runtime_timeline
            .iter()
            .any(|event| event.kind() == runtime::RuntimeEventKind::GasSwitch));
    }

    #[test]
    fn deco_gas_reduces_total_stop_time_against_bottom_gas_only_schedule() {
        let bottom_gas_only_schedule = schedule(45.0, 25.0);
        let gas_switch_schedule =
            plan_square_profile_ascent(&configuration_with_ean50(), 45.0, 25.0, "cyl_default_01")
                .expect("schedule should be calculated");

        assert!(
            gas_switch_schedule.total_decompression_stop_time_min
                < bottom_gas_only_schedule.total_decompression_stop_time_min
        );
    }

    #[test]
    fn stop_gas_ids_follow_configured_switch_depths() {
        let schedule =
            plan_square_profile_ascent(&configuration_with_ean50(), 45.0, 25.0, "cyl_default_01")
                .expect("schedule should be calculated");

        assert!(schedule
            .decompression_stops
            .iter()
            .any(|stop| stop.gas_id == "ean50_deco"));
        assert!(schedule.decompression_stops.iter().all(|stop| {
            if stop.depth_meter <= 21.0 {
                stop.gas_id == "ean50_deco"
            } else {
                stop.gas_id == "cyl_default_01"
            }
        }));
    }

    #[test]
    fn gas_switch_delay_event_is_recorded_when_deco_gas_becomes_active() {
        let schedule =
            plan_square_profile_ascent(&configuration_with_ean50(), 45.0, 25.0, "cyl_default_01")
                .expect("schedule should be calculated");

        assert_eq!(schedule.gas_switches.len(), 1);
        assert_eq!(schedule.gas_switches[0].depth_meter, 21.0);
        assert_eq!(schedule.gas_switches[0].from_gas_id, "cyl_default_01");
        assert_eq!(schedule.gas_switches[0].to_gas_id, "ean50_deco");
        assert_eq!(schedule.gas_switches[0].delay_min, 1);
        assert_eq!(schedule.total_gas_switch_delay_time_min, 1);
    }

    #[test]
    fn staged_decompression_runtime_events_include_switch_delay_and_stop_holds() {
        let planned_ascent = plan_profile_ascent_with_runtime(
            &configuration_with_ean50(),
            &[DiveProfileSegment {
                target_depth_meter: 45.0,
                duration_min: 25.0,
                gas_id: "cyl_default_01".to_string(),
            }],
        )
        .expect("planned ascent should be calculated");

        assert!(planned_ascent.ascent_schedule.requires_decompression);
        assert!(planned_ascent
            .runtime_timeline
            .iter()
            .any(|event| event.kind() == runtime::RuntimeEventKind::GasSwitch));
        assert!(planned_ascent
            .runtime_timeline
            .iter()
            .any(|event| event.kind() == runtime::RuntimeEventKind::GasSwitchDelay));
        assert!(planned_ascent
            .runtime_timeline
            .iter()
            .any(|event| event.kind() == runtime::RuntimeEventKind::DecoStopHold));
    }

    #[test]
    fn configured_gas_switch_delay_is_included_in_total_ascent_time() {
        let mut no_delay_configuration = configuration_with_ean50();
        no_delay_configuration.rates.gas_switch_delay_min = 0;
        let mut delayed_configuration = configuration_with_ean50();
        delayed_configuration.rates.gas_switch_delay_min = 2;

        let no_delay_schedule =
            plan_square_profile_ascent(&no_delay_configuration, 45.0, 25.0, "cyl_default_01")
                .expect("schedule should be calculated");
        let delayed_schedule =
            plan_square_profile_ascent(&delayed_configuration, 45.0, 25.0, "cyl_default_01")
                .expect("schedule should be calculated");

        assert_eq!(no_delay_schedule.total_gas_switch_delay_time_min, 0);
        assert_eq!(delayed_schedule.total_gas_switch_delay_time_min, 2);
        assert!(delayed_schedule.total_ascent_time_min > no_delay_schedule.total_ascent_time_min);
    }

    #[test]
    fn gas_switch_event_is_recorded_even_when_delay_is_zero() {
        let mut configuration = configuration_with_ean50();
        configuration.rates.gas_switch_delay_min = 0;

        let schedule = plan_square_profile_ascent(&configuration, 45.0, 25.0, "cyl_default_01")
            .expect("schedule should be calculated");

        assert_eq!(schedule.gas_switches.len(), 1);
        assert_eq!(schedule.gas_switches[0].delay_min, 0);
        assert_eq!(schedule.total_gas_switch_delay_time_min, 0);
    }

    #[test]
    fn gas_switch_at_deco_stops_defers_switch_and_suppresses_delay() {
        let mut configuration = configuration_with_ean50();
        configuration.rates.gas_switch_delay_min = 3;
        configuration.rates.gas_switch_at_deco_stops = true;

        let planned_ascent = plan_profile_ascent_with_runtime(
            &configuration,
            &[DiveProfileSegment {
                target_depth_meter: 45.0,
                duration_min: 25.0,
                gas_id: "cyl_default_01".to_string(),
            }],
        )
        .expect("schedule should be calculated");

        assert_eq!(planned_ascent.ascent_schedule.gas_switches.len(), 1);
        assert_eq!(planned_ascent.ascent_schedule.gas_switches[0].delay_min, 0);
        let first_deco_stop = planned_ascent
            .ascent_schedule
            .decompression_stops
            .first()
            .expect("schedule should include a decompression stop");
        assert_eq!(
            planned_ascent.ascent_schedule.gas_switches[0].depth_meter,
            first_deco_stop.depth_meter
        );
        assert!(planned_ascent.ascent_schedule.gas_switches[0].depth_meter < 21.0);
        assert_eq!(first_deco_stop.gas_id, "ean50_deco");
        assert_eq!(
            planned_ascent
                .ascent_schedule
                .total_gas_switch_delay_time_min,
            0
        );
        assert!(!planned_ascent
            .runtime_timeline
            .iter()
            .any(|event| event.kind() == runtime::RuntimeEventKind::GasSwitchDelay));
    }

    #[test]
    fn final_profile_depth_can_be_used_as_first_decompression_stop() {
        let planned_ascent = plan_profile_ascent_with_runtime(
            &default_configuration(),
            &[
                DiveProfileSegment {
                    target_depth_meter: 45.0,
                    duration_min: 20.0,
                    gas_id: "cyl_default_01".to_string(),
                },
                DiveProfileSegment {
                    target_depth_meter: 11.5,
                    duration_min: 1.0,
                    gas_id: "cyl_default_01".to_string(),
                },
            ],
        )
        .expect("final profile depth should be usable as the first stop");

        assert!(planned_ascent.ascent_schedule.requires_decompression);
        assert!(planned_ascent
            .ascent_schedule
            .decompression_stops
            .iter()
            .any(|stop| stop.depth_meter == 11.5));
        assert_eq!(planned_ascent.ascent_schedule.final_depth_meter, 0.0);
    }

    #[test]
    fn returns_none_when_selected_gas_is_missing() {
        assert_eq!(
            plan_square_profile_ascent(&default_configuration(), 30.0, 20.0, "missing_gas"),
            None
        );
    }

    #[test]
    fn returns_none_when_profile_segment_gas_is_missing() {
        assert_eq!(
            plan_profile_ascent(
                &default_configuration(),
                &[DiveProfileSegment {
                    target_depth_meter: 30.0,
                    duration_min: 20.0,
                    gas_id: "missing_gas".to_string(),
                }]
            ),
            None
        );
    }
}
