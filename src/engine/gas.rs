use super::settings::{EnvironmentSettings, GasRackEntry, GlobalSettings, RebreatherMode};

/// Standard atmospheric nitrogen fraction for surface tissue equilibration (`79%` N2, `0%` He).
pub const ATMOSPHERIC_NITROGEN_FRACTION: f64 = 0.79;

const PRESSURE_TOLERANCE_BAR: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InspiredInertGasPressures {
    pub ambient_pressure_bar: f64,
    pub inspired_pressure_bar: f64,
    pub nitrogen_bar: f64,
    pub helium_bar: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModeledGasPressures {
    pub ambient_pressure_bar: f64,
    pub inspired_pressure_bar: f64,
    pub oxygen_bar: f64,
    pub nitrogen_bar: f64,
    pub helium_bar: f64,
    pub setpoint_bar: Option<f64>,
    pub configured_setpoint_bar: Option<f64>,
    pub diluent_oxygen_bar: Option<f64>,
    pub shallow_diluent_fallback_active: bool,
    pub hyperoxic_diluent_intercepted: bool,
}

impl ModeledGasPressures {
    pub fn inert_pressures(self) -> InspiredInertGasPressures {
        InspiredInertGasPressures {
            ambient_pressure_bar: self.ambient_pressure_bar,
            inspired_pressure_bar: self.inspired_pressure_bar,
            nitrogen_bar: self.nitrogen_bar,
            helium_bar: self.helium_bar,
        }
    }
}

pub fn ambient_pressure_bar(
    depth_meter: f64,
    surface_pressure_bar: f64,
    water_density_kg_l: f64,
) -> f64 {
    surface_pressure_bar + depth_meter * water_density_kg_l / 10.0
}

pub fn inspired_gas_pressure_bar(ambient_pressure_bar: f64, lung_vapor_pressure_bar: f64) -> f64 {
    (ambient_pressure_bar - lung_vapor_pressure_bar).max(0.0)
}

/// Computes inspired inert gas pressures for ambient atmospheric air at the surface (`0 m`).
///
/// Surface tissue equilibration always breathes atmospheric air (`f_n2 = 0.79`, `f_he = 0.0`)
/// rather than the cylinder gas configured for the first underwater segment.
pub fn surface_air_inspired_pressures(
    environment: &EnvironmentSettings,
) -> InspiredInertGasPressures {
    let ambient_pressure_bar = environment.surface_pressure_bar.max(0.0);
    let inspired_pressure_bar =
        inspired_gas_pressure_bar(ambient_pressure_bar, environment.lung_vapor_pressure_bar);

    InspiredInertGasPressures {
        ambient_pressure_bar,
        inspired_pressure_bar,
        nitrogen_bar: inspired_pressure_bar * ATMOSPHERIC_NITROGEN_FRACTION,
        helium_bar: 0.0,
    }
}

/// Calculates open-circuit oxygen partial pressure (`bar`) at `depth_meter` using configured
/// ambient surface pressure and water density.
///
/// # Example
///
/// ```
/// use c17_core::{default_global_settings, gas_po2_at_depth_bar};
///
/// let settings = default_global_settings();
/// let air = &settings.gas_rack[0];
/// let po2_30m = gas_po2_at_depth_bar(30.0, &settings.environment, air);
/// assert!((po2_30m - 0.861_63).abs() < 1e-4);
/// ```
pub fn gas_po2_at_depth_bar(
    depth_meter: f64,
    environment: &EnvironmentSettings,
    gas: &GasRackEntry,
) -> f64 {
    ambient_pressure_bar(
        depth_meter,
        environment.surface_pressure_bar,
        environment.water_density_kg_l,
    ) * gas.f_o2
}

/// Calculates the Maximum Operating Depth (MOD, meters) at which `gas` reaches `max_po2_bar`
/// under `environment` surface pressure and water density.
pub fn max_operating_depth_meter_for_po2(
    max_po2_bar: f64,
    environment: &EnvironmentSettings,
    gas: &GasRackEntry,
) -> Option<f64> {
    if !max_po2_bar.is_finite()
        || max_po2_bar <= 0.0
        || !gas.f_o2.is_finite()
        || gas.f_o2 <= 0.0
        || !environment.surface_pressure_bar.is_finite()
        || !environment.water_density_kg_l.is_finite()
        || environment.water_density_kg_l <= 0.0
    {
        return None;
    }

    let target_ambient_pressure_bar = max_po2_bar / gas.f_o2;
    if target_ambient_pressure_bar <= environment.surface_pressure_bar {
        return Some(0.0);
    }

    Some(
        (target_ambient_pressure_bar - environment.surface_pressure_bar) * 10.0
            / environment.water_density_kg_l,
    )
}

/// Calculates the Minimum Operating Depth (MinOD / hypoxic ceiling, meters) shallower than which
/// `gas` drops below `min_po2_bar` under `environment` surface pressure and water density.
pub fn min_operating_depth_meter_for_po2(
    min_po2_bar: f64,
    environment: &EnvironmentSettings,
    gas: &GasRackEntry,
) -> Option<f64> {
    if !min_po2_bar.is_finite()
        || min_po2_bar < 0.0
        || !gas.f_o2.is_finite()
        || gas.f_o2 <= 0.0
        || !environment.surface_pressure_bar.is_finite()
        || !environment.water_density_kg_l.is_finite()
        || environment.water_density_kg_l <= 0.0
    {
        return None;
    }

    let target_ambient_pressure_bar = min_po2_bar / gas.f_o2;
    if target_ambient_pressure_bar <= environment.surface_pressure_bar {
        return Some(0.0);
    }

    Some(
        (target_ambient_pressure_bar - environment.surface_pressure_bar) * 10.0
            / environment.water_density_kg_l,
    )
}

/// Calculates the Equivalent Narcotic Depth (END, meters) of `gas` at `depth_meter` relative to
/// breathing air under the same `environment`.
///
/// When `oxygen_is_narcotic` is `true`, both oxygen and nitrogen are treated as equally narcotic
/// (`1 - f_he` narcotic fraction vs `1.0` for air). When `false`, only nitrogen partial pressure
/// is compared against air (`f_n2 = 0.79`).
pub fn equivalent_narcotic_depth_meter(
    depth_meter: f64,
    environment: &EnvironmentSettings,
    gas: &GasRackEntry,
    oxygen_is_narcotic: bool,
) -> f64 {
    if environment.water_density_kg_l <= 0.0 {
        return 0.0;
    }

    let ambient = ambient_pressure_bar(
        depth_meter,
        environment.surface_pressure_bar,
        environment.water_density_kg_l,
    );
    let equivalent_air_ambient_bar = if oxygen_is_narcotic {
        ambient * (gas.f_n2 + gas.f_o2).clamp(0.0, 1.0)
    } else {
        ambient * gas.f_n2.max(0.0) / ATMOSPHERIC_NITROGEN_FRACTION
    };

    ((equivalent_air_ambient_bar - environment.surface_pressure_bar) * 10.0
        / environment.water_density_kg_l)
        .max(0.0)
}

pub fn selected_gas<'a>(
    configuration: &'a GlobalSettings,
    gas_id: &str,
) -> Option<&'a GasRackEntry> {
    configuration.gas_rack.iter().find(|gas| gas.id == gas_id)
}

pub fn inspired_inert_gas_pressures(
    depth_meter: f64,
    environment: &EnvironmentSettings,
    gas: &GasRackEntry,
) -> InspiredInertGasPressures {
    let ambient_pressure_bar = ambient_pressure_bar(
        depth_meter,
        environment.surface_pressure_bar,
        environment.water_density_kg_l,
    );
    let inspired_pressure_bar =
        inspired_gas_pressure_bar(ambient_pressure_bar, environment.lung_vapor_pressure_bar);

    InspiredInertGasPressures {
        ambient_pressure_bar,
        inspired_pressure_bar,
        nitrogen_bar: inspired_pressure_bar * gas.f_n2,
        helium_bar: inspired_pressure_bar * gas.f_he,
    }
}

pub fn modeled_gas_pressures(
    configuration: &GlobalSettings,
    gas: &GasRackEntry,
    depth_meter: f64,
) -> ModeledGasPressures {
    match configuration.rebreather_setup.mode {
        RebreatherMode::Oc => {
            oc_modeled_gas_pressures(depth_meter, &configuration.environment, gas)
        }
        RebreatherMode::Ccr => {
            ccr_modeled_gas_pressures(depth_meter, &configuration.environment, gas, configuration)
        }
    }
}

pub fn modeled_inspired_inert_gas_pressures(
    configuration: &GlobalSettings,
    gas: &GasRackEntry,
    depth_meter: f64,
) -> InspiredInertGasPressures {
    modeled_gas_pressures(configuration, gas, depth_meter).inert_pressures()
}

fn oc_modeled_gas_pressures(
    depth_meter: f64,
    environment: &EnvironmentSettings,
    gas: &GasRackEntry,
) -> ModeledGasPressures {
    let inert = inspired_inert_gas_pressures(depth_meter, environment, gas);

    ModeledGasPressures {
        ambient_pressure_bar: inert.ambient_pressure_bar,
        inspired_pressure_bar: inert.inspired_pressure_bar,
        oxygen_bar: inert.ambient_pressure_bar * gas.f_o2,
        nitrogen_bar: inert.nitrogen_bar,
        helium_bar: inert.helium_bar,
        setpoint_bar: None,
        configured_setpoint_bar: None,
        diluent_oxygen_bar: None,
        shallow_diluent_fallback_active: false,
        hyperoxic_diluent_intercepted: false,
    }
}

fn ccr_modeled_gas_pressures(
    depth_meter: f64,
    environment: &EnvironmentSettings,
    gas: &GasRackEntry,
    configuration: &GlobalSettings,
) -> ModeledGasPressures {
    let ambient_pressure_bar = ambient_pressure_bar(
        depth_meter,
        environment.surface_pressure_bar,
        environment.water_density_kg_l,
    );
    let inspired_pressure_bar =
        inspired_gas_pressure_bar(ambient_pressure_bar, environment.lung_vapor_pressure_bar);
    let configured_setpoint_bar = configuration
        .rebreather_setup
        .ccr_options
        .default_setpoint_bar;
    let diluent_oxygen_bar = ambient_pressure_bar * gas.f_o2;
    let diluent_inert_fraction = gas.f_n2 + gas.f_he;
    let shallow_diluent_fallback_active =
        ambient_pressure_bar < configured_setpoint_bar - PRESSURE_TOLERANCE_BAR;
    let hyperoxic_diluent_intercepted = !shallow_diluent_fallback_active
        && diluent_oxygen_bar > configured_setpoint_bar + PRESSURE_TOLERANCE_BAR;
    let (effective_setpoint_bar, nitrogen_bar, helium_bar) = if shallow_diluent_fallback_active {
        (
            diluent_oxygen_bar,
            inspired_pressure_bar * gas.f_n2,
            inspired_pressure_bar * gas.f_he,
        )
    } else if diluent_inert_fraction > 0.0 {
        let effective_setpoint_bar = configured_setpoint_bar.max(diluent_oxygen_bar);
        let inert_pressure_bar = (inspired_pressure_bar - effective_setpoint_bar).max(0.0);
        (
            effective_setpoint_bar,
            inert_pressure_bar * gas.f_n2 / diluent_inert_fraction,
            inert_pressure_bar * gas.f_he / diluent_inert_fraction,
        )
    } else {
        (configured_setpoint_bar.max(diluent_oxygen_bar), 0.0, 0.0)
    };

    ModeledGasPressures {
        ambient_pressure_bar,
        inspired_pressure_bar,
        oxygen_bar: effective_setpoint_bar,
        nitrogen_bar,
        helium_bar,
        setpoint_bar: Some(effective_setpoint_bar),
        configured_setpoint_bar: Some(configured_setpoint_bar),
        diluent_oxygen_bar: Some(diluent_oxygen_bar),
        shallow_diluent_fallback_active,
        hyperoxic_diluent_intercepted,
    }
}

pub fn ccr_shallow_setpoint_fallback_depth_meter(configuration: &GlobalSettings) -> Option<f64> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return None;
    }

    let environment = &configuration.environment;
    let target_ambient_pressure_bar = configuration
        .rebreather_setup
        .ccr_options
        .default_setpoint_bar;
    let depth_meter = (target_ambient_pressure_bar - environment.surface_pressure_bar) * 10.0
        / environment.water_density_kg_l;

    (depth_meter.is_finite() && depth_meter > PRESSURE_TOLERANCE_BAR).then_some(depth_meter)
}

pub fn ccr_setpoint_transition_depths_meter(
    configuration: &GlobalSettings,
    gas: &GasRackEntry,
) -> Vec<f64> {
    let mut depths = Vec::with_capacity(2);

    if let Some(depth_meter) = ccr_shallow_setpoint_fallback_depth_meter(configuration) {
        depths.push(depth_meter);
    }
    if let Some(depth_meter) = ccr_diluent_setpoint_crossover_depth_meter(configuration, gas) {
        if depths
            .iter()
            .all(|existing| (existing - depth_meter).abs() > PRESSURE_TOLERANCE_BAR)
        {
            depths.push(depth_meter);
        }
    }

    depths.sort_by(f64::total_cmp);
    depths
}

pub fn ccr_diluent_setpoint_crossover_depth_meter(
    configuration: &GlobalSettings,
    gas: &GasRackEntry,
) -> Option<f64> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) || gas.f_o2 <= 0.0 {
        return None;
    }

    let environment = &configuration.environment;
    let target_ambient_pressure_bar = configuration
        .rebreather_setup
        .ccr_options
        .default_setpoint_bar
        / gas.f_o2;
    let depth_meter = (target_ambient_pressure_bar - environment.surface_pressure_bar) * 10.0
        / environment.water_density_kg_l;

    depth_meter.is_finite().then_some(depth_meter.max(0.0))
}

#[cfg(test)]
pub fn selected_inspired_inert_gas_pressures(
    configuration: &GlobalSettings,
    gas_id: &str,
    depth_meter: f64,
) -> Option<InspiredInertGasPressures> {
    selected_gas(configuration, gas_id)
        .map(|gas| inspired_inert_gas_pressures(depth_meter, &configuration.environment, gas))
}

#[cfg(test)]
mod tests {
    use super::super::settings::*;
    use super::super::test_support::default_configuration;
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {actual} to be close to {expected}"
        );
    }

    fn default_environment() -> EnvironmentSettings {
        default_configuration().environment
    }

    fn air_gas() -> GasRackEntry {
        default_configuration()
            .gas_rack
            .into_iter()
            .next()
            .expect("default configuration should include air")
    }

    fn ccr_configuration() -> GlobalSettings {
        let mut configuration = default_configuration();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        configuration
            .rebreather_setup
            .ccr_options
            .default_setpoint_bar = 1.1;
        configuration
    }

    fn trimix_diluent() -> GasRackEntry {
        GasRackEntry {
            id: "trimix_diluent".to_string(),
            name: "Trimix Diluent".to_string(),
            f_o2: 0.16,
            f_he: 0.45,
            f_n2: 0.39,
            usage_type: GasUsageType::Bottom,
            switch_depth_meter: 0.0,
            max_operating_depth_meter: 77.0,
            is_diluent: true,
            is_bailout: false,
            tank_volume_liter: None,
            start_pressure_bar: None,
        }
    }

    #[test]
    fn calculates_air_inspired_inert_gas_pressure_at_surface() {
        let environment = default_environment();
        let gas = air_gas();

        let pressures = inspired_inert_gas_pressures(0.0, &environment, &gas);

        assert_close(pressures.ambient_pressure_bar, 1.013);
        assert_close(pressures.inspired_pressure_bar, 0.9563);
        assert_close(pressures.nitrogen_bar, 0.9563 * 0.79);
        assert_close(pressures.helium_bar, 0.0);
    }

    #[test]
    fn calculates_air_inspired_inert_gas_pressure_at_depth() {
        let environment = default_environment();
        let gas = air_gas();

        let pressures = inspired_inert_gas_pressures(30.0, &environment, &gas);

        assert_close(pressures.ambient_pressure_bar, 4.103);
        assert_close(pressures.inspired_pressure_bar, 4.0463);
        assert_close(pressures.nitrogen_bar, 4.0463 * 0.79);
        assert_close(pressures.helium_bar, 0.0);
    }

    #[test]
    fn calculates_selected_gas_inspired_inert_pressures() {
        let configuration = default_configuration();

        let pressures =
            selected_inspired_inert_gas_pressures(&configuration, "cyl_default_01", 30.0)
                .expect("selected gas should exist");

        assert_close(pressures.nitrogen_bar, 4.0463 * 0.79);
        assert_close(pressures.helium_bar, 0.0);
    }

    #[test]
    fn returns_none_when_selected_gas_is_missing() {
        let configuration = default_configuration();

        assert!(
            selected_inspired_inert_gas_pressures(&configuration, "missing_gas", 30.0).is_none()
        );
    }

    #[test]
    fn oc_modeled_pressures_match_existing_selected_gas_inert_loading() {
        let configuration = default_configuration();
        let gas = air_gas();

        let modeled = modeled_gas_pressures(&configuration, &gas, 30.0);

        assert_close(modeled.oxygen_bar, 4.103 * 0.21);
        assert_close(modeled.nitrogen_bar, 4.0463 * 0.79);
        assert_close(modeled.helium_bar, 0.0);
        assert_eq!(modeled.setpoint_bar, None);
        assert_eq!(modeled.configured_setpoint_bar, None);
        assert_eq!(modeled.diluent_oxygen_bar, None);
        assert!(!modeled.shallow_diluent_fallback_active);
        assert!(!modeled.hyperoxic_diluent_intercepted);
    }

    #[test]
    fn ccr_surface_pressure_below_setpoint_uses_raw_diluent_fractions() {
        let configuration = ccr_configuration();
        let gas = air_gas();

        let modeled = modeled_gas_pressures(&configuration, &gas, 0.0);
        let inspired_pressure_bar = 1.013 - 0.0567;
        let raw_diluent_oxygen_bar = 1.013 * gas.f_o2;

        assert_close(modeled.oxygen_bar, raw_diluent_oxygen_bar);
        assert_close(modeled.nitrogen_bar, inspired_pressure_bar * gas.f_n2);
        assert_close(modeled.helium_bar, inspired_pressure_bar * gas.f_he);
        assert_eq!(modeled.setpoint_bar, Some(raw_diluent_oxygen_bar));
        assert_eq!(modeled.configured_setpoint_bar, Some(1.1));
        assert!(modeled.shallow_diluent_fallback_active);
        assert!(!modeled.hyperoxic_diluent_intercepted);
    }

    #[test]
    fn ccr_air_diluent_uses_fixed_setpoint_and_reduced_inert_loading() {
        let configuration = ccr_configuration();
        let gas = air_gas();

        let modeled = modeled_gas_pressures(&configuration, &gas, 30.0);

        assert_close(modeled.oxygen_bar, 1.1);
        assert_close(modeled.nitrogen_bar, 4.0463 - 1.1);
        assert_close(modeled.helium_bar, 0.0);
        assert_eq!(modeled.setpoint_bar, Some(1.1));
        assert_eq!(modeled.configured_setpoint_bar, Some(1.1));
        assert_close(
            modeled.diluent_oxygen_bar.expect("diluent pO2"),
            4.103 * 0.21,
        );
        assert!(!modeled.shallow_diluent_fallback_active);
        assert!(!modeled.hyperoxic_diluent_intercepted);
    }

    #[test]
    fn ccr_trimix_diluent_splits_inert_remainder_by_diluent_ratio() {
        let configuration = ccr_configuration();
        let gas = trimix_diluent();

        let modeled = modeled_gas_pressures(&configuration, &gas, 45.0);
        let inert_remainder = modeled.inspired_pressure_bar - 1.1;
        let inert_fraction = gas.f_n2 + gas.f_he;

        assert_close(modeled.oxygen_bar, 1.1);
        assert_close(
            modeled.nitrogen_bar,
            inert_remainder * gas.f_n2 / inert_fraction,
        );
        assert_close(
            modeled.helium_bar,
            inert_remainder * gas.f_he / inert_fraction,
        );
    }

    #[test]
    fn ccr_hyperoxic_diluent_sets_the_minimum_loop_oxygen_pressure() {
        let configuration = ccr_configuration();
        let gas = air_gas();

        let modeled = modeled_gas_pressures(&configuration, &gas, 45.0);
        let diluent_oxygen_bar = modeled.ambient_pressure_bar * gas.f_o2;
        let inert_remainder = modeled.inspired_pressure_bar - diluent_oxygen_bar;

        assert_close(modeled.oxygen_bar, diluent_oxygen_bar);
        assert_close(
            modeled.setpoint_bar.expect("effective setpoint"),
            diluent_oxygen_bar,
        );
        assert_close(
            modeled
                .configured_setpoint_bar
                .expect("configured setpoint"),
            1.1,
        );
        assert_close(
            modeled.diluent_oxygen_bar.expect("diluent pO2"),
            diluent_oxygen_bar,
        );
        assert_close(modeled.nitrogen_bar, inert_remainder);
        assert!(!modeled.shallow_diluent_fallback_active);
        assert!(modeled.hyperoxic_diluent_intercepted);
    }

    #[test]
    fn calculates_ccr_shallow_setpoint_fallback_depth() {
        let configuration = ccr_configuration();
        let gas = air_gas();
        let crossover = ccr_shallow_setpoint_fallback_depth_meter(&configuration)
            .expect("1.1 bar setpoint exceeds sea-level surface pressure");
        let expected = (1.1 - 1.013) * 10.0 / 1.03;

        assert_close(crossover, expected);
        assert!(
            modeled_gas_pressures(&configuration, &gas, crossover / 2.0)
                .shallow_diluent_fallback_active
        );
        assert!(
            !modeled_gas_pressures(&configuration, &gas, crossover).shallow_diluent_fallback_active
        );
        assert!(ccr_shallow_setpoint_fallback_depth_meter(&default_configuration()).is_none());
    }

    #[test]
    fn setpoint_transition_depths_include_shallow_and_hyperoxic_boundaries() {
        let configuration = ccr_configuration();
        let gas = air_gas();
        let depths = ccr_setpoint_transition_depths_meter(&configuration, &gas);

        assert_eq!(depths.len(), 2);
        assert_eq!(
            depths[0],
            ccr_shallow_setpoint_fallback_depth_meter(&configuration).unwrap()
        );
        assert_eq!(
            depths[1],
            ccr_diluent_setpoint_crossover_depth_meter(&configuration, &gas).unwrap()
        );
    }

    #[test]
    fn calculates_ccr_diluent_setpoint_crossover_depth() {
        let configuration = ccr_configuration();
        let gas = air_gas();

        let crossover = ccr_diluent_setpoint_crossover_depth_meter(&configuration, &gas)
            .expect("air has a CCR crossover depth");
        let pressures = modeled_gas_pressures(&configuration, &gas, crossover);

        assert_close(pressures.oxygen_bar, 1.1);
        assert!(!pressures.hyperoxic_diluent_intercepted);
        assert!(
            ccr_diluent_setpoint_crossover_depth_meter(&default_configuration(), &gas).is_none()
        );
    }

    #[test]
    fn computes_ambient_mod_minod_and_equivalent_narcotic_depth() {
        let environment = default_environment();
        let air = air_gas();
        let mut tx10_50 = air_gas();
        tx10_50.name = "Tx 10/50".to_string();
        tx10_50.f_o2 = 0.10;
        tx10_50.f_he = 0.50;
        tx10_50.f_n2 = 0.40;

        let air_mod = max_operating_depth_meter_for_po2(1.4, &environment, &air)
            .expect("air should have a valid MOD");
        assert_close(air_mod, ((1.4 / 0.21) - 1.013) * 10.0 / 1.03);
        assert_close(gas_po2_at_depth_bar(air_mod, &environment, &air), 1.4);

        let air_minod = min_operating_depth_meter_for_po2(0.16, &environment, &air)
            .expect("air should have a 0m MinOD");
        assert_close(air_minod, 0.0);

        let tx_minod = min_operating_depth_meter_for_po2(0.16, &environment, &tx10_50)
            .expect("hypoxic trimix should have a positive MinOD");
        assert_close(tx_minod, (1.6 - 1.013) * 10.0 / 1.03);
        assert_close(gas_po2_at_depth_bar(tx_minod, &environment, &tx10_50), 0.16);

        // Nominal gauge environment (1.0 bar surface, 1.0 kg/L) matches the 45.0 m textbook END at 100 m.
        let mut nominal_env = environment.clone();
        nominal_env.surface_pressure_bar = 1.0;
        nominal_env.water_density_kg_l = 1.0;
        assert_close(
            equivalent_narcotic_depth_meter(100.0, &nominal_env, &tx10_50, true),
            45.0,
        );
        assert_close(
            equivalent_narcotic_depth_meter(30.0, &environment, &air, false),
            30.0,
        );
    }

    #[test]
    fn surface_air_equilibration_uses_atmospheric_nitrogen_without_helium() {
        let environment = default_environment();
        let surface = surface_air_inspired_pressures(&environment);

        assert_close(surface.ambient_pressure_bar, 1.013);
        assert_close(surface.inspired_pressure_bar, 1.013 - 0.0567);
        assert_close(surface.nitrogen_bar, (1.013 - 0.0567) * 0.79);
        assert_close(surface.helium_bar, 0.0);
    }
}
