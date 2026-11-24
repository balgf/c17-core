use super::super::gas::gas_po2_at_depth_bar;
use super::super::helpers::{
    configured_ascent_step_meter, segment_duration_min, tissues_allow_depth,
};
use super::super::runtime::RuntimeEvent;
use super::super::settings::{GasRackEntry, GlobalSettings};
use super::super::tissue::{update_modeled_linear_depth, TissueState};

pub(super) struct DirectAscentRuntime {
    pub total_ascent_time_min: f64,
    pub runtime_events: Vec<RuntimeEvent>,
}

pub(super) fn direct_ascent_runtime(
    initial_tissues: TissueState,
    target_depth_meter: f64,
    bottom_gas: &GasRackEntry,
    configuration: &GlobalSettings,
) -> Option<DirectAscentRuntime> {
    if gas_po2_at_depth_bar(0.0, &configuration.environment, bottom_gas) + 1e-9
        < configuration.gas_thresholds.po2_min_bar
    {
        return None;
    }

    if !tissues_allow_depth(
        &initial_tissues,
        target_depth_meter,
        configuration.conservatism.gf_high,
        &configuration.environment,
    ) {
        return None;
    }

    let mut current_depth_meter = target_depth_meter;
    let mut tissues = initial_tissues;
    let mut ascent_time_min = 0.0;
    let mut runtime_events = Vec::new();

    while current_depth_meter > 0.0 {
        let next_depth_meter = (current_depth_meter
            - configured_ascent_step_meter(configuration.rates.stop_interval_meter))
        .max(0.0);
        let duration_min = segment_duration_min(
            current_depth_meter - next_depth_meter,
            configuration
                .rates
                .ascent_profile
                .bottom_to_first_stop_meter_per_min,
        );
        tissues = update_modeled_linear_depth(
            tissues,
            configuration,
            bottom_gas,
            current_depth_meter,
            next_depth_meter,
            duration_min,
        );
        ascent_time_min += duration_min;
        runtime_events.push(RuntimeEvent::Ascent {
            start_depth_meter: current_depth_meter,
            end_depth_meter: next_depth_meter,
            duration_min,
            gas_id: bottom_gas.id.clone(),
        });

        if !tissues_allow_depth(
            &tissues,
            next_depth_meter,
            configuration.conservatism.gf_high,
            &configuration.environment,
        ) {
            return None;
        }
        current_depth_meter = next_depth_meter;
    }

    Some(DirectAscentRuntime {
        total_ascent_time_min: ascent_time_min,
        runtime_events,
    })
}
