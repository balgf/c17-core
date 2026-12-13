use super::gas::ambient_pressure_bar;
use super::planner::{
    BailoutGasVolumeEvent, BailoutGasVolumePlan, BailoutGasVolumeTotal, DiveProfileSegmentInput,
    GasAdequacyStatus, GasCylinderAccounting, GasVolumeEvent, GasVolumePlan, GasVolumeTotal,
    TurnPressureDriver, TurnPressurePlan,
};
use super::runtime::{post_bottom_events, RuntimeEvent, RuntimeEventKind};
use super::settings::{EnvironmentSettings, GlobalSettings, RebreatherMode};

const PRESSURE_TOLERANCE_BAR: f64 = 1e-6;
const DEPTH_TOLERANCE_METER: f64 = 1e-6;

pub(super) fn calculate_oc_gas_volume_plan(
    bottom_rmv_liter_per_min: f64,
    deco_rmv_liter_per_min: f64,
    environment: &EnvironmentSettings,
    events: &[RuntimeEvent],
) -> GasVolumePlan {
    let event_consumption = events
        .iter()
        .enumerate()
        .filter_map(|(event_index, event)| {
            let (gas_id, duration_min, average_ambient_pressure_bar) =
                event_volume_inputs(event, environment)?;
            let event_kind = event.kind();
            let rmv_liter_per_min = match event_kind {
                RuntimeEventKind::Descent
                | RuntimeEventKind::ConstantDepthSegment
                | RuntimeEventKind::ProfileTransition => bottom_rmv_liter_per_min,
                RuntimeEventKind::Ascent
                | RuntimeEventKind::GasSwitchDelay
                | RuntimeEventKind::DecoStopHold => deco_rmv_liter_per_min,
                RuntimeEventKind::GasSwitch => return None,
            };
            let surface_volume_liter =
                rmv_liter_per_min * average_ambient_pressure_bar * duration_min;

            Some(GasVolumeEvent {
                event_index,
                event_kind,
                gas_id: gas_id.to_string(),
                rmv_liter_per_min,
                duration_min,
                average_ambient_pressure_bar,
                surface_volume_liter,
            })
        })
        .collect::<Vec<_>>();
    let mut gas_totals = Vec::<GasVolumeTotal>::new();

    for event in &event_consumption {
        if let Some(total) = gas_totals
            .iter_mut()
            .find(|total| total.gas_id == event.gas_id)
        {
            total.surface_volume_liter += event.surface_volume_liter;
        } else {
            gas_totals.push(GasVolumeTotal {
                gas_id: event.gas_id.clone(),
                surface_volume_liter: event.surface_volume_liter,
                cylinder: None,
            });
        }
    }

    GasVolumePlan {
        bottom_rmv_liter_per_min,
        deco_rmv_liter_per_min,
        total_surface_volume_liter: gas_totals
            .iter()
            .map(|total| total.surface_volume_liter)
            .sum(),
        event_consumption,
        gas_totals,
    }
}

pub(super) fn calculate_oc_turn_pressure_plan(
    configuration: &GlobalSettings,
    profile_segments: &[DiveProfileSegmentInput],
    events: &[RuntimeEvent],
    gas_volume_plan: Option<&GasVolumePlan>,
) -> Option<TurnPressurePlan> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Oc) {
        return None;
    }

    let anchor_segment = deepest_segment(profile_segments)?;
    let bottom_gas = configuration
        .gas_rack
        .iter()
        .find(|gas| gas.id == anchor_segment.gas_id)?;
    let bottom_rmv = configuration
        .planner_setup
        .bottom_rmv_liter_per_min
        .or(configuration.planner_setup.deco_rmv_liter_per_min);
    let tp_settings = &configuration.planner_setup.turn_pressure;

    // Only emit a turn pressure plan when the diver has RMV, tank volume, or starting pressure.
    if bottom_rmv.is_none()
        && bottom_gas.tank_volume_liter.is_none()
        && bottom_gas.start_pressure_bar.is_none()
    {
        return None;
    }

    let anchor_depth_meter = anchor_segment.target_depth_meter;
    let post_bottom_events = post_bottom_events(events);
    let ascent_target_depth_meter = first_switch_off_gas_depth(post_bottom_events, &bottom_gas.id)
        .filter(|&depth| depth <= anchor_depth_meter + DEPTH_TOLERANCE_METER)
        .map(|depth| depth.min(anchor_depth_meter))
        .unwrap_or(0.0);

    let emergency_rmv_liter_per_min =
        bottom_rmv.map(|rmv| rmv * tp_settings.min_gas_rmv_multiplier);
    let minimum_gas_volume_liter = emergency_rmv_liter_per_min.map(|emergency_rmv| {
        let anchor_pressure = ambient_pressure_bar(
            anchor_depth_meter,
            configuration.environment.surface_pressure_bar,
            configuration.environment.water_density_kg_l,
        );
        let solve_volume =
            emergency_rmv * anchor_pressure * tp_settings.min_gas_problem_solving_min;

        let target_pressure = ambient_pressure_bar(
            ascent_target_depth_meter,
            configuration.environment.surface_pressure_bar,
            configuration.environment.water_density_kg_l,
        );
        let direct_ascent_time_min = (anchor_depth_meter - ascent_target_depth_meter).max(0.0)
            / configuration
                .rates
                .ascent_profile
                .bottom_to_first_stop_meter_per_min;
        let direct_ascent_volume =
            emergency_rmv * ((anchor_pressure + target_pressure) / 2.0) * direct_ascent_time_min;

        let actual_post_bottom_volume: f64 = post_bottom_events
            .iter()
            .filter_map(|event| event_volume_inputs(event, &configuration.environment))
            .filter(|(gas_id, _, _)| *gas_id == bottom_gas.id)
            .map(|(_, duration_min, avg_pressure)| emergency_rmv * avg_pressure * duration_min)
            .sum();

        solve_volume + actual_post_bottom_volume.max(direct_ascent_volume)
    });

    let tank_volume_liter = bottom_gas.tank_volume_liter;
    let start_pressure_bar = bottom_gas.start_pressure_bar;
    let minimum_gas_pressure_bar = match (minimum_gas_volume_liter, tank_volume_liter) {
        (Some(volume_liter), Some(tank_liter)) => Some(volume_liter / tank_liter),
        _ => None,
    };

    let reserve_floor_bar = tp_settings.reserve_floor_bar;
    let effective_reserve_bar =
        minimum_gas_pressure_bar.map_or(reserve_floor_bar, |mg_bar| mg_bar.max(reserve_floor_bar));

    let usable_pressure_bar =
        start_pressure_bar.map(|start_bar| (start_bar - effective_reserve_bar).max(0.0));
    let fraction_turn_pressure_bar =
        match (start_pressure_bar, tp_settings.rule.remaining_fraction()) {
            (Some(start_bar), Some(fraction)) => Some(start_bar * fraction),
            _ => None,
        };
    let min_gas_turn_pressure_bar = start_pressure_bar.map(|start_bar| {
        if start_bar <= effective_reserve_bar {
            start_bar
        } else {
            effective_reserve_bar + (start_bar - effective_reserve_bar) / 2.0
        }
    });

    let (governing_turn_pressure_bar, governing_driver) =
        match (fraction_turn_pressure_bar, min_gas_turn_pressure_bar) {
            (Some(fraction_turn), Some(min_gas_turn)) => {
                if fraction_turn + PRESSURE_TOLERANCE_BAR >= min_gas_turn {
                    (Some(fraction_turn), Some(TurnPressureDriver::FractionRule))
                } else {
                    let driver = if minimum_gas_pressure_bar
                        .is_some_and(|mg_bar| mg_bar > reserve_floor_bar + PRESSURE_TOLERANCE_BAR)
                    {
                        TurnPressureDriver::MinimumGas
                    } else {
                        TurnPressureDriver::ReserveFloor
                    };
                    (Some(min_gas_turn), Some(driver))
                }
            }
            (None, Some(min_gas_turn)) => {
                let driver = if minimum_gas_pressure_bar
                    .is_some_and(|mg_bar| mg_bar > reserve_floor_bar + PRESSURE_TOLERANCE_BAR)
                {
                    TurnPressureDriver::MinimumGas
                } else {
                    TurnPressureDriver::ReserveFloor
                };
                (Some(min_gas_turn), Some(driver))
            }
            _ => (None, None),
        };

    let planned_bottom_volume_liter = gas_volume_plan.and_then(|plan| {
        plan.gas_totals
            .iter()
            .find(|total| total.gas_id == bottom_gas.id)
            .map(|total| total.surface_volume_liter)
    });
    let planned_consumed_pressure_bar = match (planned_bottom_volume_liter, tank_volume_liter) {
        (Some(volume_liter), Some(tank_liter)) => Some(volume_liter / tank_liter),
        _ => None,
    };
    let planned_ending_pressure_bar = match (start_pressure_bar, planned_consumed_pressure_bar) {
        (Some(start_bar), Some(consumed_bar)) => Some(start_bar - consumed_bar),
        _ => None,
    };
    let adequacy_status = planned_ending_pressure_bar
        .map(|end_bar| classify_adequacy(end_bar, effective_reserve_bar));

    Some(TurnPressurePlan {
        bottom_gas_id: bottom_gas.id.clone(),
        anchor_depth_meter,
        ascent_target_depth_meter,
        rule: tp_settings.rule,
        reserve_floor_bar,
        tank_volume_liter,
        start_pressure_bar,
        emergency_rmv_liter_per_min,
        problem_solving_min: tp_settings.min_gas_problem_solving_min,
        minimum_gas_volume_liter,
        minimum_gas_pressure_bar,
        effective_reserve_bar,
        fraction_turn_pressure_bar,
        min_gas_turn_pressure_bar,
        governing_turn_pressure_bar,
        governing_driver,
        usable_pressure_bar,
        planned_consumed_pressure_bar,
        planned_ending_pressure_bar,
        adequacy_status,
    })
}

pub(super) fn attach_cylinder_accounting(
    configuration: &GlobalSettings,
    gas_volume_plan: &mut GasVolumePlan,
    turn_pressure_plan: Option<&TurnPressurePlan>,
) {
    let default_reserve_bar = configuration.planner_setup.turn_pressure.reserve_floor_bar;

    for total in &mut gas_volume_plan.gas_totals {
        let Some(gas) = configuration
            .gas_rack
            .iter()
            .find(|entry| entry.id == total.gas_id)
        else {
            continue;
        };

        if gas.tank_volume_liter.is_none() && gas.start_pressure_bar.is_none() {
            total.cylinder = None;
            continue;
        }

        let tank_volume_liter = gas.tank_volume_liter;
        let start_pressure_bar = gas.start_pressure_bar;
        let start_gas_volume_liter = match (tank_volume_liter, start_pressure_bar) {
            (Some(tank), Some(start)) => Some(tank * start),
            _ => None,
        };
        let consumed_pressure_bar = tank_volume_liter.map(|tank| total.surface_volume_liter / tank);
        let ending_pressure_bar = match (start_pressure_bar, consumed_pressure_bar) {
            (Some(start), Some(consumed)) => Some(start - consumed),
            _ => None,
        };
        let reserve_pressure_bar = turn_pressure_plan
            .filter(|tp| tp.bottom_gas_id == total.gas_id)
            .map_or(default_reserve_bar, |tp| tp.effective_reserve_bar);
        let adequacy_status =
            ending_pressure_bar.map(|end_bar| classify_adequacy(end_bar, reserve_pressure_bar));

        total.cylinder = Some(GasCylinderAccounting {
            tank_volume_liter,
            start_pressure_bar,
            start_gas_volume_liter,
            consumed_pressure_bar,
            ending_pressure_bar,
            reserve_pressure_bar: Some(reserve_pressure_bar),
            adequacy_status,
        });
    }
}

fn classify_adequacy(ending_pressure_bar: f64, reserve_pressure_bar: f64) -> GasAdequacyStatus {
    if ending_pressure_bar <= PRESSURE_TOLERANCE_BAR {
        GasAdequacyStatus::Insufficient
    } else if ending_pressure_bar + PRESSURE_TOLERANCE_BAR < reserve_pressure_bar {
        GasAdequacyStatus::BelowReserve
    } else {
        GasAdequacyStatus::Sufficient
    }
}

fn deepest_segment(segments: &[DiveProfileSegmentInput]) -> Option<&DiveProfileSegmentInput> {
    let max_depth = segments
        .iter()
        .map(|segment| segment.target_depth_meter)
        .reduce(f64::max)?;

    segments
        .iter()
        .rev()
        .find(|segment| (segment.target_depth_meter - max_depth).abs() <= 1e-9)
}

fn first_switch_off_gas_depth(events: &[RuntimeEvent], bottom_gas_id: &str) -> Option<f64> {
    events.iter().find_map(|event| match event {
        RuntimeEvent::GasSwitch {
            depth_meter,
            from_gas_id,
            to_gas_id,
        } if from_gas_id == bottom_gas_id && to_gas_id != bottom_gas_id => Some(*depth_meter),
        _ => None,
    })
}

pub(super) fn calculate_bailout_gas_volume_plan(
    rmv_liter_per_min: f64,
    environment: &EnvironmentSettings,
    events: &[RuntimeEvent],
) -> BailoutGasVolumePlan {
    let event_consumption = events
        .iter()
        .enumerate()
        .filter_map(|(event_index, event)| {
            let (gas_id, duration_min, average_ambient_pressure_bar) =
                event_volume_inputs(event, environment)?;
            let surface_volume_liter =
                rmv_liter_per_min * average_ambient_pressure_bar * duration_min;

            Some(BailoutGasVolumeEvent {
                event_index,
                event_kind: event.kind(),
                gas_id: gas_id.to_string(),
                duration_min,
                average_ambient_pressure_bar,
                surface_volume_liter,
            })
        })
        .collect::<Vec<_>>();
    let mut gas_totals = Vec::<BailoutGasVolumeTotal>::new();

    for event in &event_consumption {
        if let Some(total) = gas_totals
            .iter_mut()
            .find(|total| total.gas_id == event.gas_id)
        {
            total.surface_volume_liter += event.surface_volume_liter;
        } else {
            gas_totals.push(BailoutGasVolumeTotal {
                gas_id: event.gas_id.clone(),
                surface_volume_liter: event.surface_volume_liter,
            });
        }
    }

    BailoutGasVolumePlan {
        rmv_liter_per_min,
        total_surface_volume_liter: gas_totals
            .iter()
            .map(|total| total.surface_volume_liter)
            .sum(),
        event_consumption,
        gas_totals,
    }
}

fn event_volume_inputs<'a>(
    event: &'a RuntimeEvent,
    environment: &EnvironmentSettings,
) -> Option<(&'a str, f64, f64)> {
    let pressure_at = |depth_meter| {
        ambient_pressure_bar(
            depth_meter,
            environment.surface_pressure_bar,
            environment.water_density_kg_l,
        )
    };

    match event {
        RuntimeEvent::Descent {
            start_depth_meter,
            end_depth_meter,
            duration_min,
            gas_id,
        }
        | RuntimeEvent::ProfileTransition {
            start_depth_meter,
            end_depth_meter,
            duration_min,
            gas_id,
        }
        | RuntimeEvent::Ascent {
            start_depth_meter,
            end_depth_meter,
            duration_min,
            gas_id,
        } => Some((
            gas_id,
            *duration_min,
            (pressure_at(*start_depth_meter) + pressure_at(*end_depth_meter)) / 2.0,
        )),
        RuntimeEvent::ConstantDepthSegment {
            depth_meter,
            duration_min,
            gas_id,
        } => Some((gas_id, *duration_min, pressure_at(*depth_meter))),
        RuntimeEvent::GasSwitch { .. } => None,
        RuntimeEvent::GasSwitchDelay {
            depth_meter,
            duration_min,
            gas_id,
        }
        | RuntimeEvent::DecoStopHold {
            depth_meter,
            duration_min,
            gas_id,
        } => Some((gas_id, f64::from(*duration_min), pressure_at(*depth_meter))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::settings::AltitudeMode;

    fn environment() -> EnvironmentSettings {
        EnvironmentSettings {
            altitude_mode: AltitudeMode::Manual,
            elevation_meters: 0.0,
            assume_tissue_equilibration: true,
            surface_pressure_bar: 1.0,
            water_density_kg_l: 1.0,
            lung_vapor_pressure_bar: 0.0567,
        }
    }

    #[test]
    fn applies_rmv_at_average_ambient_pressure_and_aggregates_by_gas() {
        let events = vec![
            RuntimeEvent::Ascent {
                start_depth_meter: 30.0,
                end_depth_meter: 20.0,
                duration_min: 1.0,
                gas_id: "gas-a".into(),
            },
            RuntimeEvent::DecoStopHold {
                depth_meter: 20.0,
                duration_min: 2,
                gas_id: "gas-a".into(),
            },
            RuntimeEvent::GasSwitch {
                depth_meter: 20.0,
                from_gas_id: "gas-a".into(),
                to_gas_id: "gas-b".into(),
            },
            RuntimeEvent::GasSwitchDelay {
                depth_meter: 20.0,
                duration_min: 1,
                gas_id: "gas-b".into(),
            },
            RuntimeEvent::Ascent {
                start_depth_meter: 20.0,
                end_depth_meter: 0.0,
                duration_min: 2.0,
                gas_id: "gas-b".into(),
            },
        ];

        let plan = calculate_bailout_gas_volume_plan(20.0, &environment(), &events);

        assert_eq!(plan.event_consumption.len(), 4);
        assert!((plan.event_consumption[0].average_ambient_pressure_bar - 3.5).abs() < 1e-9);
        assert!((plan.gas_totals[0].surface_volume_liter - 190.0).abs() < 1e-9);
        assert_eq!(plan.gas_totals[0].gas_id, "gas-a");
        assert!((plan.gas_totals[1].surface_volume_liter - 140.0).abs() < 1e-9);
        assert_eq!(plan.gas_totals[1].gas_id, "gas-b");
        assert!((plan.total_surface_volume_liter - 330.0).abs() < 1e-9);
    }

    #[test]
    fn open_circuit_plan_applies_bottom_and_deco_rmv_per_phase() {
        let events = vec![
            RuntimeEvent::Descent {
                start_depth_meter: 0.0,
                end_depth_meter: 30.0,
                duration_min: 2.0,
                gas_id: "bottom".into(),
            },
            RuntimeEvent::ConstantDepthSegment {
                depth_meter: 30.0,
                duration_min: 10.0,
                gas_id: "bottom".into(),
            },
            RuntimeEvent::Ascent {
                start_depth_meter: 30.0,
                end_depth_meter: 20.0,
                duration_min: 1.0,
                gas_id: "bottom".into(),
            },
            RuntimeEvent::GasSwitch {
                depth_meter: 20.0,
                from_gas_id: "bottom".into(),
                to_gas_id: "ean50".into(),
            },
            RuntimeEvent::GasSwitchDelay {
                depth_meter: 20.0,
                duration_min: 1,
                gas_id: "ean50".into(),
            },
            RuntimeEvent::DecoStopHold {
                depth_meter: 20.0,
                duration_min: 2,
                gas_id: "ean50".into(),
            },
            RuntimeEvent::Ascent {
                start_depth_meter: 20.0,
                end_depth_meter: 0.0,
                duration_min: 2.0,
                gas_id: "ean50".into(),
            },
        ];

        let plan = calculate_oc_gas_volume_plan(20.0, 15.0, &environment(), &events);

        // Descent: 20 * 2.5 * 2 = 100 L
        // Bottom:  20 * 4.0 * 10 = 800 L
        // Ascent (30->20): 15 * 3.5 * 1 = 52.5 L  -> bottom total = 952.5 L
        // Switch delay (20m): 15 * 3.0 * 1 = 45 L
        // Deco stop (20m):    15 * 3.0 * 2 = 90 L
        // Ascent (20->0):     15 * 2.0 * 2 = 60 L -> ean50 total = 195 L
        assert_eq!(plan.event_consumption.len(), 6);
        assert_eq!(plan.gas_totals.len(), 2);
        assert_eq!(plan.gas_totals[0].gas_id, "bottom");
        assert!((plan.gas_totals[0].surface_volume_liter - 952.5).abs() < 1e-9);
        assert_eq!(plan.gas_totals[1].gas_id, "ean50");
        assert!((plan.gas_totals[1].surface_volume_liter - 195.0).abs() < 1e-9);
        assert!((plan.total_surface_volume_liter - 1147.5).abs() < 1e-9);
    }

    #[test]
    fn minimum_gas_matches_analytical_formula_and_handles_boundary_cases() {
        let mut config = crate::engine::settings::default_global_settings();
        config.environment = environment();
        config
            .rates
            .ascent_profile
            .bottom_to_first_stop_meter_per_min = 10.0;
        config.planner_setup.bottom_rmv_liter_per_min = Some(20.0);
        config.planner_setup.deco_rmv_liter_per_min = Some(15.0);
        config.planner_setup.turn_pressure.min_gas_rmv_multiplier = 2.0;
        config
            .planner_setup
            .turn_pressure
            .min_gas_problem_solving_min = 1.0;
        config.planner_setup.turn_pressure.reserve_floor_bar = 50.0;
        config.gas_rack[0].tank_volume_liter = Some(20.0);
        config.gas_rack[0].start_pressure_bar = Some(200.0);

        let segments = vec![DiveProfileSegmentInput {
            target_depth_meter: 30.0,
            duration_min: 20.0,
            gas_id: "cyl_default_01".to_string(),
        }];
        let events = vec![
            RuntimeEvent::ConstantDepthSegment {
                depth_meter: 30.0,
                duration_min: 20.0,
                gas_id: "cyl_default_01".to_string(),
            },
            RuntimeEvent::Ascent {
                start_depth_meter: 30.0,
                end_depth_meter: 0.0,
                duration_min: 3.0,
                gas_id: "cyl_default_01".to_string(),
            },
        ];

        // Emergency RMV = 40 L/min, surface P = 1.0 bar, density = 1.0 kg/L
        // Solve: 40 * 4.0 * 1.0 = 160 L
        // Ascent 30m -> 0m (avg 2.5 bar, 3.0 min): 40 * 2.5 * 3.0 = 300 L
        // Total Min Gas = 460 L -> in 20L tank = 23 bar (< 50 bar reserve floor)
        let mut vol = calculate_oc_gas_volume_plan(20.0, 15.0, &config.environment, &events);
        let tp = calculate_oc_turn_pressure_plan(&config, &segments, &events, Some(&vol))
            .expect("turn pressure plan");

        assert!((tp.emergency_rmv_liter_per_min.unwrap() - 40.0).abs() < 1e-9);
        assert!((tp.minimum_gas_volume_liter.unwrap() - 460.0).abs() < 1e-9);
        assert!((tp.minimum_gas_pressure_bar.unwrap() - 23.0).abs() < 1e-9);
        assert!((tp.effective_reserve_bar - 50.0).abs() < 1e-9);
        assert!((tp.usable_pressure_bar.unwrap() - 150.0).abs() < 1e-9);
        assert_eq!(tp.adequacy_status, Some(GasAdequacyStatus::Sufficient));

        attach_cylinder_accounting(&config, &mut vol, Some(&tp));
        let cyl = vol.gas_totals[0]
            .cylinder
            .as_ref()
            .expect("cylinder accounting");
        assert!((cyl.start_gas_volume_liter.unwrap() - 4000.0).abs() < 1e-9);
        // Bottom 20*4*20 = 1600 L + Ascent 15*2.5*3 = 112.5 L = 1712.5 L -> 85.625 bar consumed
        assert!((cyl.consumed_pressure_bar.unwrap() - 85.625).abs() < 1e-9);
        assert!((cyl.ending_pressure_bar.unwrap() - 114.375).abs() < 1e-9);
        assert_eq!(cyl.adequacy_status, Some(GasAdequacyStatus::Sufficient));

        // Switch right at anchor depth (e.g. ceiling at 21m switching immediately to EAN50):
        // ascent_target_depth_meter stays 21.0 instead of discontinuously jumping to 0.0.
        let at_anchor_segments = vec![DiveProfileSegmentInput {
            target_depth_meter: 21.0,
            duration_min: 30.0,
            gas_id: "cyl_default_01".to_string(),
        }];
        let at_anchor_events = vec![
            RuntimeEvent::ConstantDepthSegment {
                depth_meter: 21.0,
                duration_min: 30.0,
                gas_id: "cyl_default_01".to_string(),
            },
            RuntimeEvent::GasSwitch {
                depth_meter: 21.0,
                from_gas_id: "cyl_default_01".to_string(),
                to_gas_id: "ean50".to_string(),
            },
            RuntimeEvent::Ascent {
                start_depth_meter: 21.0,
                end_depth_meter: 0.0,
                duration_min: 2.1,
                gas_id: "ean50".to_string(),
            },
        ];
        let tp_anchor =
            calculate_oc_turn_pressure_plan(&config, &at_anchor_segments, &at_anchor_events, None)
                .expect("turn pressure plan at switch depth");
        assert!((tp_anchor.ascent_target_depth_meter - 21.0).abs() < 1e-9);
        // Solve only: 40 * 3.1 * 1.0 = 124 L
        assert!((tp_anchor.minimum_gas_volume_liter.unwrap() - 124.0).abs() < 1e-9);

        // Reserve floor exceeding 1/3 start pressure governs with ReserveFloor driver
        config.planner_setup.turn_pressure.reserve_floor_bar = 80.0;
        let tp_floor = calculate_oc_turn_pressure_plan(&config, &segments, &events, Some(&vol))
            .expect("reserve floor plan");
        assert_eq!(
            tp_floor.governing_driver,
            Some(TurnPressureDriver::ReserveFloor)
        );
        // (200 + 80) / 2 = 140 bar > Thirds (133.33 bar)
        assert!((tp_floor.governing_turn_pressure_bar.unwrap() - 140.0).abs() < 1e-9);

        // Start pressure <= effective reserve clamps turn pressure to start pressure
        config.gas_rack[0].start_pressure_bar = Some(60.0);
        let tp_low_start = calculate_oc_turn_pressure_plan(&config, &segments, &events, Some(&vol))
            .expect("low start pressure plan");
        assert!((tp_low_start.usable_pressure_bar.unwrap() - 0.0).abs() < 1e-9);
        assert!((tp_low_start.governing_turn_pressure_bar.unwrap() - 60.0).abs() < 1e-9);

        // Omitting RMV, tank volume, and start pressure suppresses TurnPressurePlan
        config.planner_setup.bottom_rmv_liter_per_min = None;
        config.planner_setup.deco_rmv_liter_per_min = None;
        config.gas_rack[0].tank_volume_liter = None;
        config.gas_rack[0].start_pressure_bar = None;
        assert!(calculate_oc_turn_pressure_plan(&config, &segments, &events, None).is_none());
    }
}
