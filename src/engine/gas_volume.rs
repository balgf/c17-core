use super::gas::ambient_pressure_bar;
use super::planner::{
    BailoutGasVolumeEvent, BailoutGasVolumePlan, BailoutGasVolumeTotal, GasVolumeEvent,
    GasVolumePlan, GasVolumeTotal,
};
use super::runtime::{RuntimeEvent, RuntimeEventKind};
use super::settings::EnvironmentSettings;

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
}
