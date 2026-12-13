use super::gas::ambient_pressure_bar;
use super::runtime::RuntimeEvent;
use super::schedule::GasSwitchEvent;
use super::settings::{GasRackEntry, GlobalSettings};

pub(crate) const NITROGEN_FRACTION_INCREASE_THRESHOLD: f64 = 0.20;
pub(crate) const NITROGEN_PARTIAL_PRESSURE_INCREASE_THRESHOLD_BAR: f64 = 0.50;

const FRACTION_TOLERANCE: f64 = 1e-9;

pub(crate) fn ascent_transition_warnings(
    configuration: &GlobalSettings,
    gas_switches: &[GasSwitchEvent],
) -> Vec<String> {
    if !configuration
        .planner_setup
        .show_warnings_for_isobaric_counterdiffusion
    {
        return Vec::new();
    }

    gas_switches
        .iter()
        .filter_map(|gas_switch| {
            transition_warning_for_switch(
                configuration,
                gas_switch.depth_meter,
                &gas_switch.from_gas_id,
                &gas_switch.to_gas_id,
            )
        })
        .collect()
}

pub(crate) fn runtime_transition_warnings(
    configuration: &GlobalSettings,
    runtime_timeline: &[RuntimeEvent],
    ascent_gas_switches: &[GasSwitchEvent],
) -> Vec<String> {
    if !configuration
        .planner_setup
        .show_warnings_for_isobaric_counterdiffusion
    {
        return Vec::new();
    }

    runtime_timeline
        .iter()
        .filter_map(|event| match event {
            RuntimeEvent::GasSwitch {
                depth_meter,
                from_gas_id,
                to_gas_id,
            } => {
                if *depth_meter <= FRACTION_TOLERANCE {
                    return None;
                }
                let already_reported = ascent_gas_switches.iter().any(|sw| {
                    (sw.depth_meter - depth_meter).abs() <= FRACTION_TOLERANCE
                        && sw.from_gas_id == *from_gas_id
                        && sw.to_gas_id == *to_gas_id
                });
                if already_reported {
                    return None;
                }
                transition_warning_for_switch(configuration, *depth_meter, from_gas_id, to_gas_id)
            }
            _ => None,
        })
        .collect()
}

fn transition_warning_for_switch(
    configuration: &GlobalSettings,
    depth_meter: f64,
    from_gas_id: &str,
    to_gas_id: &str,
) -> Option<String> {
    let from_gas = gas(configuration, from_gas_id)?;
    let to_gas = gas(configuration, to_gas_id)?;
    let nitrogen_increase = to_gas.f_n2 - from_gas.f_n2;
    let helium_decrease = from_gas.f_he - to_gas.f_he;

    if helium_decrease <= FRACTION_TOLERANCE || nitrogen_increase <= FRACTION_TOLERANCE {
        return None;
    }

    let ambient_bar = ambient_pressure_bar(
        depth_meter,
        configuration.environment.surface_pressure_bar,
        configuration.environment.water_density_kg_l,
    );
    let delta_pp_n2_bar = ambient_bar * nitrogen_increase;
    let rule_of_fifths_violation = to_gas.f_he <= FRACTION_TOLERANCE
        && (5.0 * nitrogen_increase > helium_decrease + FRACTION_TOLERANCE);
    let fraction_exceeded =
        nitrogen_increase > NITROGEN_FRACTION_INCREASE_THRESHOLD + FRACTION_TOLERANCE;
    let delta_pp_exceeded =
        delta_pp_n2_bar > NITROGEN_PARTIAL_PRESSURE_INCREASE_THRESHOLD_BAR + FRACTION_TOLERANCE;

    if !fraction_exceeded && !delta_pp_exceeded && !rule_of_fifths_violation {
        return None;
    }

    let reason = if fraction_exceeded {
        format!(
            "increases nitrogen by {:.1} percentage points",
            nitrogen_increase * 100.0
        )
    } else if delta_pp_exceeded {
        format!(
            "increases nitrogen partial pressure by {:.2} bar (> 0.50 bar)",
            delta_pp_n2_bar
        )
    } else {
        format!(
            "violates the 5:1 nitrogen increase to helium drop ratio ({:.1} vs {:.1} percentage points)",
            nitrogen_increase * 100.0,
            helium_decrease * 100.0
        )
    };

    Some(format!(
        "Potential ICD gas transition at {:.1} m: {} to {} reduces helium and {}. Gas-fraction screen only; tissue saturation is not modeled.",
        depth_meter,
        from_gas.name,
        to_gas.name,
        reason,
    ))
}

fn gas<'a>(configuration: &'a GlobalSettings, id: &str) -> Option<&'a GasRackEntry> {
    configuration.gas_rack.iter().find(|gas| gas.id == id)
}

#[cfg(test)]
mod tests {
    use super::super::settings::{GasRackEntry, GasUsageType};
    use super::super::test_support::default_configuration;
    use super::*;

    fn gas(id: &str, name: &str, oxygen: f64, helium: f64, nitrogen: f64) -> GasRackEntry {
        GasRackEntry {
            id: id.to_string(),
            name: name.to_string(),
            f_o2: oxygen,
            f_he: helium,
            f_n2: nitrogen,
            usage_type: GasUsageType::Deco,
            switch_depth_meter: 21.0,
            max_operating_depth_meter: 21.0,
            is_diluent: false,
            is_bailout: false,
            tank_volume_liter: None,
            start_pressure_bar: None,
        }
    }

    fn switch() -> GasSwitchEvent {
        GasSwitchEvent {
            depth_meter: 21.0,
            from_gas_id: "trimix".to_string(),
            to_gas_id: "nitrox".to_string(),
            delay_min: 1,
        }
    }

    #[test]
    fn flags_helium_drop_with_nitrogen_increase_above_source_threshold() {
        let mut configuration = default_configuration();
        configuration.gas_rack = vec![
            gas("trimix", "Tx12/65", 0.12, 0.65, 0.23),
            gas("nitrox", "Nx50", 0.50, 0.0, 0.50),
        ];

        let warnings = ascent_transition_warnings(&configuration, &[switch()]);

        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Tx12/65 to Nx50"));
        assert!(warnings[0].contains("27.0 percentage points"));
        assert!(warnings[0].contains("tissue saturation is not modeled"));
    }

    #[test]
    fn keeps_strict_twenty_percentage_point_boundary_and_requires_helium_drop() {
        let mut configuration = default_configuration();
        configuration.gas_rack = vec![
            gas("trimix", "From", 0.47, 0.30, 0.23),
            gas("nitrox", "Exact boundary", 0.27, 0.30, 0.43),
        ];
        assert!(ascent_transition_warnings(&configuration, &[switch()]).is_empty());

        configuration.gas_rack[1] = gas("nitrox", "Nitrogen only", 0.29, 0.30, 0.41);
        assert!(ascent_transition_warnings(&configuration, &[switch()]).is_empty());
    }

    #[test]
    fn disabled_setting_suppresses_transition_screen() {
        let mut configuration = default_configuration();
        configuration.gas_rack = vec![
            gas("trimix", "Tx12/65", 0.12, 0.65, 0.23),
            gas("nitrox", "Nx50", 0.50, 0.0, 0.50),
        ];
        configuration
            .planner_setup
            .show_warnings_for_isobaric_counterdiffusion = false;

        assert!(ascent_transition_warnings(&configuration, &[switch()]).is_empty());
    }
}
