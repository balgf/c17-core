use super::super::error::PlanError;
use super::super::gas::selected_gas;
use super::super::gas_volume::calculate_bailout_gas_volume_plan;
use super::super::runtime::{self, RuntimeProfileSegment};
use super::super::schedule::{self, DiveProfileSegment};
use super::super::settings::{GasRackEntry, GasUsageType, GlobalSettings, RebreatherMode};
use super::super::tissue::TissueState;
use super::BailoutPlanResult;

const DEPTH_TOLERANCE_METER: f64 = 1e-9;

pub(super) fn validate_setup(
    configuration: &GlobalSettings,
    deepest_profile_depth_meter: f64,
) -> Result<(), PlanError> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr)
        || !configuration.gas_rack.iter().any(|gas| gas.is_bailout)
    {
        return Ok(());
    }

    if select_floor_gas(configuration, deepest_profile_depth_meter).is_none() {
        return Err(PlanError::new(format!(
            "CCR bailout track requires a designated bottom bailout gas with an MOD of at least {deepest_profile_depth_meter:.1} m."
        )));
    }

    Ok(())
}

pub(super) fn calculate_deepest_point_track_from_tissues(
    configuration: &GlobalSettings,
    profile_segments: &[DiveProfileSegment],
    initial_tissues: TissueState,
) -> Result<Option<BailoutPlanResult>, PlanError> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr)
        || !configuration.gas_rack.iter().any(|gas| gas.is_bailout)
    {
        return Ok(None);
    }

    let trigger_segment_index =
        deepest_profile_segment_index(profile_segments).ok_or_else(|| {
            PlanError::new("CCR bailout track requires at least one profile segment.")
        })?;
    let trigger_segments = &profile_segments[..=trigger_segment_index];
    let runtime_segments = trigger_segments
        .iter()
        .map(|segment| RuntimeProfileSegment {
            target_depth_meter: segment.target_depth_meter,
            duration_min: segment.duration_min,
            gas_id: segment.gas_id.clone(),
        })
        .collect::<Vec<_>>();
    let trigger_runtime = runtime::build_profile_runtime_from_tissues(
        configuration,
        &runtime_segments,
        initial_tissues,
    )
    .ok_or_else(|| "Unable to build the CCR bailout trigger runtime.".to_string())?;
    let trigger_tissues = runtime::apply_profile_runtime_from_tissues(
        configuration,
        &trigger_runtime,
        initial_tissues,
    )
    .ok_or_else(|| "Unable to calculate tissues at the CCR bailout trigger.".to_string())?;
    let trigger_runtime_min = runtime::total_runtime_min(&trigger_runtime.events);
    let trigger_depth_meter = trigger_runtime.final_depth_meter;
    let trigger_diluent_gas_id = trigger_runtime.final_gas_id;
    let floor_gas = select_floor_gas(configuration, trigger_depth_meter).ok_or_else(|| {
        format!(
            "CCR bailout track requires a designated bottom bailout gas with an MOD of at least {trigger_depth_meter:.1} m."
        )
    })?;
    let initial_bailout_gas_id = floor_gas.id.clone();
    let bailout_configuration = bailout_configuration(configuration);
    let bailout_floor_gas = selected_gas(&bailout_configuration, &initial_bailout_gas_id)
        .ok_or_else(|| "Unable to select the CCR floor bailout gas.".to_string())?;
    let planned_ascent = schedule::plan_ascent_from_tissues(
        trigger_tissues,
        trigger_depth_meter,
        bailout_floor_gas,
        &bailout_configuration,
    )
    .ok_or_else(|| "Unable to calculate the CCR emergency bailout ascent.".to_string())?;
    let runtime_exposures =
        runtime::build_runtime_exposures(&bailout_configuration, &planned_ascent.runtime_timeline)
            .ok_or_else(|| "Unable to build CCR bailout gas exposure rows.".to_string())?;
    let tissue_snapshots = runtime::build_tissue_snapshots_from_state(
        &bailout_configuration,
        trigger_tissues,
        trigger_depth_meter,
        trigger_runtime_min,
        &planned_ascent.runtime_timeline,
    )
    .ok_or_else(|| "Unable to build CCR bailout tissue snapshots.".to_string())?;
    let gas_volume_plan =
        configuration
            .planner_setup
            .bailout_rmv_liter_per_min
            .map(|rmv_liter_per_min| {
                calculate_bailout_gas_volume_plan(
                    rmv_liter_per_min,
                    &bailout_configuration.environment,
                    &planned_ascent.runtime_timeline,
                )
            });

    Ok(Some(BailoutPlanResult {
        trigger_depth_meter,
        trigger_runtime_min,
        trigger_diluent_gas_id,
        initial_bailout_gas_id,
        ascent_schedule: planned_ascent.ascent_schedule,
        runtime_timeline: planned_ascent.runtime_timeline,
        runtime_exposures,
        tissue_snapshots,
        gas_volume_plan,
    }))
}

fn deepest_profile_segment_index(segments: &[DiveProfileSegment]) -> Option<usize> {
    let deepest_depth_meter = segments
        .iter()
        .map(|segment| segment.target_depth_meter)
        .reduce(f64::max)?;

    segments.iter().rposition(|segment| {
        (segment.target_depth_meter - deepest_depth_meter).abs() <= DEPTH_TOLERANCE_METER
    })
}

fn select_floor_gas(
    configuration: &GlobalSettings,
    trigger_depth_meter: f64,
) -> Option<&GasRackEntry> {
    configuration
        .gas_rack
        .iter()
        .filter(|gas| {
            gas.is_bailout
                && matches!(gas.usage_type, GasUsageType::Bottom)
                && trigger_depth_meter <= gas.max_operating_depth_meter + DEPTH_TOLERANCE_METER
        })
        .max_by(|candidate, selected| {
            candidate
                .f_o2
                .total_cmp(&selected.f_o2)
                .then_with(|| {
                    selected
                        .max_operating_depth_meter
                        .total_cmp(&candidate.max_operating_depth_meter)
                })
                .then_with(|| selected.id.cmp(&candidate.id))
        })
}

fn bailout_configuration(configuration: &GlobalSettings) -> GlobalSettings {
    let mut bailout_configuration = configuration.clone();
    bailout_configuration.rebreather_setup.mode = RebreatherMode::Oc;
    bailout_configuration.gas_rack.retain(|gas| gas.is_bailout);
    bailout_configuration
}

#[cfg(test)]
mod tests {
    use super::super::super::test_support::{
        default_configuration, ean50_bailout_gas, trimix_18_45_bailout_gas,
    };
    use super::*;

    #[test]
    fn selects_the_richest_depth_capable_bottom_bailout_gas() {
        let mut configuration = default_configuration();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        let mut lean_floor_gas = trimix_18_45_bailout_gas();
        lean_floor_gas.id = "lean-floor".into();
        lean_floor_gas.f_o2 = 0.15;
        lean_floor_gas.f_n2 = 0.40;
        configuration.gas_rack.extend([
            lean_floor_gas,
            trimix_18_45_bailout_gas(),
            ean50_bailout_gas(),
        ]);

        let selected = select_floor_gas(&configuration, 60.0).expect("floor gas");

        assert_eq!(selected.id, "bailout_tx18_45");
    }

    #[test]
    fn deepest_trigger_uses_the_last_segment_at_maximum_depth() {
        let segments = vec![
            DiveProfileSegment {
                target_depth_meter: 60.0,
                duration_min: 10.0,
                gas_id: "diluent".into(),
            },
            DiveProfileSegment {
                target_depth_meter: 30.0,
                duration_min: 5.0,
                gas_id: "diluent".into(),
            },
            DiveProfileSegment {
                target_depth_meter: 60.0,
                duration_min: 5.0,
                gas_id: "diluent".into(),
            },
            DiveProfileSegment {
                target_depth_meter: 21.0,
                duration_min: 5.0,
                gas_id: "diluent".into(),
            },
        ];

        assert_eq!(deepest_profile_segment_index(&segments), Some(2));
    }
}
