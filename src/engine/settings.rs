use serde::{de::Error as _, Deserialize, Deserializer, Serialize};

use super::algorithm::buhlmann::{DEFAULT_GF_HIGH, DEFAULT_GF_LOW};

/// Complete metric configuration passed to [`crate::calculate_plan`].
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSettings {
    /// Ambient surface pressure, water density, altitude, and lung vapor settings.
    pub environment: EnvironmentSettings,
    /// Gradient Factor conservatism limits.
    pub conservatism: ConservatismSettings,
    /// Descent, ascent, stop spacing, and gas-switch timing parameters.
    pub rates: RateSettings,
    /// Partial pressure exposure limits (`pO2`, `pN2`, `pHe`, and MOD thresholds).
    pub gas_thresholds: GasThresholdSettings,
    /// Open-circuit vs. fixed-setpoint CCR breathing configuration.
    pub rebreather_setup: RebreatherSettings,
    /// Additional planner behavior flags, RMV rates, turn-pressure rules, and contingency preferences.
    pub planner_setup: PlannerSettings,
    /// Configured open-circuit cylinders or CCR diluent/bailout gases.
    pub gas_rack: Vec<GasRackEntry>,
}

/// Ambient atmospheric and water-column parameters in metric units.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentSettings {
    /// How [`Self::surface_pressure_bar`] was obtained.
    pub altitude_mode: AltitudeMode,
    /// Site elevation above sea level in meters (used when `altitude_mode == AltitudeMode::Elevation`).
    pub elevation_meters: f64,
    /// Whether surface tissues are assumed equilibrated with ambient air prior to descent.
    pub assume_tissue_equilibration: bool,
    /// Atmospheric pressure at the water surface in bar (sea-level default `1.013`).
    pub surface_pressure_bar: f64,
    /// Water density in `kg/L` (saltwater default `1.03`, freshwater `1.00`).
    pub water_density_kg_l: f64,
    /// Alveolar water-vapor partial pressure in bar (Bühlmann default `0.0567`).
    pub lung_vapor_pressure_bar: f64,
}

/// Source used to determine surface atmospheric pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AltitudeMode {
    /// User-entered surface pressure in bar.
    Manual,
    /// Derived from [`EnvironmentSettings::elevation_meters`] via the U.S. Standard Atmosphere.
    Elevation,
    /// Supplied by an ambient pressure sensor.
    Sensor,
}

/// Bühlmann Gradient Factor conservatism parameters.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConservatismSettings {
    /// Gradient Factor Low (`0.05..=1.0`, default `0.30`), governing the first decompression stop.
    pub gf_low: f64,
    /// Gradient Factor High (`0.05..=1.0`, default `0.70`), governing the surfacing ceiling.
    pub gf_high: f64,
    /// Advisory UI hint flag for helium GF presets (does not alter engine math directly).
    pub auto_optimize_helium: bool,
}

/// Vertical travel rates, decompression stop spacing, and gas-switch timing.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateSettings {
    /// When `true`, descent duration counts toward the first bottom segment's total duration.
    pub include_descent_in_bottom_time: bool,
    /// Descent rate in meters per minute (`m/min`).
    pub descent_meter_per_min: f64,
    /// Segmented ascent rates from bottom to surface.
    pub ascent_profile: AscentProfileSettings,
    /// Vertical increment between consecutive decompression stops in meters (typically `3.0`).
    pub stop_interval_meter: f64,
    /// Depth of the shallowest decompression stop in meters (typically `3.0` or `6.0`).
    pub last_stop_depth_meter: f64,
    /// Time in whole minutes held at a gas-switch depth during an open-circuit switch.
    pub gas_switch_delay_min: u32,
    /// When `true`, gas switches occur only at decompression stop depths.
    pub gas_switch_at_deco_stops: bool,
}

/// Segmented ascent rates in meters per minute (`m/min`).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AscentProfileSettings {
    /// Ascent rate from the bottom profile to the first decompression stop (`m/min`).
    pub bottom_to_first_stop_meter_per_min: f64,
    /// Ascent rate between consecutive decompression stops (`m/min`).
    pub between_stops_meter_per_min: f64,
    /// Final ascent rate from the last stop to the surface (`m/min`).
    pub last_stop_to_surface_meter_per_min: f64,
}

/// Partial-pressure operating limits in bar.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasThresholdSettings {
    /// Minimum inspired oxygen partial pressure in bar (hypoxia floor, default `0.16`).
    pub po2_min_bar: f64,
    /// Maximum allowable oxygen partial pressure in bar (default `1.65`).
    pub po2_max_bar: f64,
    /// Maximum oxygen partial pressure used for bottom/travel gas MOD limits in bar (default `1.40`).
    pub bottom_gas_po2_mod_bar: f64,
    /// Maximum oxygen partial pressure used for decompression gas MOD limits in bar (default `1.65`).
    pub deco_gas_po2_mod_bar: f64,
    /// Maximum nitrogen partial pressure threshold in bar (narcosis warning limit, default `4.0`).
    pub pn2_max_bar: f64,
    /// Maximum helium partial pressure threshold in bar (HPNS warning limit, default `13.0`).
    pub phe_max_bar: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GasThresholdSettingsWire {
    po2_min_bar: f64,
    po2_max_bar: f64,
    #[serde(default)]
    bottom_gas_po2_mod_bar: Option<f64>,
    #[serde(default)]
    deco_gas_po2_mod_bar: Option<f64>,
    pn2_max_bar: f64,
    phe_max_bar: f64,
    #[serde(default)]
    po2_mod_calculation_bar: Option<f64>,
}

impl<'de> Deserialize<'de> for GasThresholdSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let settings = GasThresholdSettingsWire::deserialize(deserializer)?;
        let bottom_gas_po2_mod_bar = settings
            .bottom_gas_po2_mod_bar
            .or(settings.po2_mod_calculation_bar)
            .ok_or_else(|| D::Error::missing_field("bottomGasPo2ModBar"))?;
        let deco_gas_po2_mod_bar = settings
            .deco_gas_po2_mod_bar
            .or(settings.po2_mod_calculation_bar)
            .ok_or_else(|| D::Error::missing_field("decoGasPo2ModBar"))?;

        Ok(Self {
            po2_min_bar: settings.po2_min_bar,
            po2_max_bar: settings.po2_max_bar,
            bottom_gas_po2_mod_bar,
            deco_gas_po2_mod_bar,
            pn2_max_bar: settings.pn2_max_bar,
            phe_max_bar: settings.phe_max_bar,
        })
    }
}

/// Breathing apparatus mode and closed-circuit rebreather options.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebreatherSettings {
    /// Active breathing mode (`Oc` or `Ccr`).
    pub mode: RebreatherMode,
    /// Fixed-setpoint CCR parameters (applied when `mode == RebreatherMode::Ccr`).
    pub ccr_options: CcrOptions,
}

/// Supported breathing circuit modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum RebreatherMode {
    /// Open-circuit scuba breathing directly from configured cylinders.
    #[serde(rename = "OC")]
    Oc,
    /// Fixed-setpoint closed-circuit rebreather breathing loop gas over a designated diluent.
    #[serde(rename = "CCR")]
    Ccr,
}

/// Fixed-setpoint closed-circuit rebreather options.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CcrOptions {
    /// Target loop oxygen partial pressure in bar (default `1.1`).
    pub default_setpoint_bar: f64,
    /// Display preference flag for oxygen sensor readouts (does not alter engine math).
    pub show_o2_sensor_values: bool,
    /// Display preference flag for plotting modeled CCR setpoints (does not alter engine math).
    pub show_ccr_setpoints: bool,
    /// Legacy option for permitting open-circuit gases as diluents.
    pub allow_oc_gas_as_diluent: bool,
    /// Display preference fraction for gas-plot scaling.
    pub gasplot_fraction: f64,
}

/// Gas management rule used to compute open-circuit turn pressure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnPressureRule {
    /// Classic rule of thirds: turn after consuming one-third of starting pressure (`2/3` remaining).
    #[default]
    RuleOfThirds,
    /// Conservative rule of fourths: turn after consuming one-fourth of starting pressure (`3/4` remaining).
    RuleOfFourths,
    /// Overhead/deep rule of sixths: turn after consuming one-sixth of starting pressure (`5/6` remaining).
    RuleOfSixths,
    /// Turn at half of usable gas above the effective Minimum Gas / reserve floor.
    MinimumGasOnly,
}

impl TurnPressureRule {
    /// Returns the fraction of starting pressure remaining at turn under a pure pressure-fraction rule,
    /// or `None` when [`Self::MinimumGasOnly`] is selected.
    pub const fn remaining_fraction(self) -> Option<f64> {
        match self {
            Self::RuleOfThirds => Some(2.0 / 3.0),
            Self::RuleOfFourths => Some(3.0 / 4.0),
            Self::RuleOfSixths => Some(5.0 / 6.0),
            Self::MinimumGasOnly => None,
        }
    }

    /// Returns a concise human-readable label for this turn pressure rule.
    pub const fn label(self) -> &'static str {
        match self {
            Self::RuleOfThirds => "Thirds (1/3)",
            Self::RuleOfFourths => "Fourths (1/4)",
            Self::RuleOfSixths => "Sixths (1/6)",
            Self::MinimumGasOnly => "Min Gas only",
        }
    }
}

/// Configuration for open-circuit turn pressure and Minimum Gas (Rock Bottom) reserves.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnPressureSettings {
    /// Gas-management rule governing turn pressure alongside Minimum Gas.
    pub rule: TurnPressureRule,
    /// Hard minimum reserve pressure floor in bar (default `50.0` bar).
    pub reserve_floor_bar: f64,
    /// Multiplier applied to bottom RMV for emergency Minimum Gas calculation (default `2.0` for 2-diver sharing).
    pub min_gas_rmv_multiplier: f64,
    /// Problem-solving stabilization duration at anchor depth in minutes (default `1.0`).
    pub min_gas_problem_solving_min: f64,
}

impl Default for TurnPressureSettings {
    fn default() -> Self {
        Self {
            rule: TurnPressureRule::RuleOfThirds,
            reserve_floor_bar: 50.0,
            min_gas_rmv_multiplier: 2.0,
            min_gas_problem_solving_min: 1.0,
        }
    }
}

/// Configuration for automatic What-If overrun and Lost Gas contingency schedules.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContingencySettings {
    /// Extra bottom duration added for time-exceeded contingencies in minutes (default `3.0`).
    pub extra_time_min: f64,
    /// Extra depth added for depth-exceeded contingencies in meters (default `5.0`).
    pub extra_depth_meter: f64,
    /// Master toggle for auto-generating open-circuit Lost Gas schedules (one per configured OC deco gas).
    pub include_lost_gas: bool,
    /// Whether to also generate a combined Lost All Deco schedule when `include_lost_gas` is `true`
    /// and multiple OC deco gases are configured.
    pub include_lost_all_deco: bool,
}

impl Default for ContingencySettings {
    fn default() -> Self {
        Self {
            extra_time_min: 3.0,
            extra_depth_meter: 5.0,
            include_lost_gas: true,
            include_lost_all_deco: true,
        }
    }
}

/// Additional decompression planner toggles and optional RMV gas-consumption rates.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerSettings {
    /// When `true`, screens ascent gas switches for isobaric counterdiffusion (ICD) warnings.
    pub show_warnings_for_isobaric_counterdiffusion: bool,
    /// Optional open-circuit bottom/working respiratory minute volume (`L/min` surface-equivalent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_rmv_liter_per_min: Option<f64>,
    /// Optional open-circuit decompression/ascent respiratory minute volume (`L/min` surface-equivalent).
    /// Falls back to [`Self::bottom_rmv_liter_per_min`] when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deco_rmv_liter_per_min: Option<f64>,
    /// Optional open-circuit bailout respiratory minute volume (`L/min` surface-equivalent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bailout_rmv_liter_per_min: Option<f64>,
    /// Open-circuit turn pressure and Minimum Gas (Rock Bottom) reserve rules.
    #[serde(default)]
    pub turn_pressure: TurnPressureSettings,
    /// What-If overrun and Lost Gas contingency schedule preferences.
    #[serde(default)]
    pub contingencies: ContingencySettings,
}

/// A breathing gas mixture entry in the diver's gas rack.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasRackEntry {
    /// Stable unique identifier referenced by dive profile segments and schedule events.
    pub id: String,
    /// Human-readable gas label (e.g., `"Air"`, `"Tx 18/45"`, `"EAN50"`, `"O2"`).
    pub name: String,
    /// Oxygen fraction (`0.0..=1.0`).
    pub f_o2: f64,
    /// Helium fraction (`0.0..=1.0`).
    pub f_he: f64,
    /// Nitrogen fraction (`0.0..=1.0`, with `f_o2 + f_he + f_n2 ≈ 1.0`).
    pub f_n2: f64,
    /// Intended role in open-circuit planning (`Bottom`, `Travel`, or `Deco`).
    pub usage_type: GasUsageType,
    /// Planned open-circuit switch depth in meters (used for `Deco` gases).
    pub switch_depth_meter: f64,
    /// Configured maximum operating depth (MOD) in meters.
    pub max_operating_depth_meter: f64,
    /// Whether this mixture is designated as an eligible CCR diluent.
    pub is_diluent: bool,
    /// Whether this mixture is designated as an eligible CCR open-circuit bailout cylinder.
    pub is_bailout: bool,
    /// Optional physical internal cylinder water volume in liters (e.g., `12.0` single, `24.0` twins, `11.1` AL80).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tank_volume_liter: Option<f64>,
    /// Optional starting cylinder fill pressure in bar (e.g., `200.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_pressure_bar: Option<f64>,
}

/// Functional role of a cylinder in open-circuit dive planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum GasUsageType {
    /// Primary bottom gas mixture.
    #[serde(rename = "BOTTOM")]
    Bottom,
    /// Decompression stage gas switched to on ascent at or shallower than its switch depth.
    #[serde(rename = "DECO")]
    Deco,
    /// Intermediate travel gas used on descent/ascent through depths outside bottom-gas limits.
    #[serde(rename = "TRAVEL")]
    Travel,
}

/// Returns the default sea-level saltwater open-circuit air configuration (`GF 30/70`).
pub fn default_global_settings() -> GlobalSettings {
    GlobalSettings {
        environment: EnvironmentSettings {
            altitude_mode: AltitudeMode::Manual,
            elevation_meters: 0.0,
            assume_tissue_equilibration: true,
            surface_pressure_bar: 1.013,
            water_density_kg_l: 1.03,
            lung_vapor_pressure_bar: 0.0567,
        },
        conservatism: ConservatismSettings {
            gf_low: DEFAULT_GF_LOW,
            gf_high: DEFAULT_GF_HIGH,
            auto_optimize_helium: false,
        },
        rates: RateSettings {
            include_descent_in_bottom_time: true,
            descent_meter_per_min: 18.0,
            ascent_profile: AscentProfileSettings {
                bottom_to_first_stop_meter_per_min: 10.0,
                between_stops_meter_per_min: 3.0,
                last_stop_to_surface_meter_per_min: 1.0,
            },
            stop_interval_meter: 3.0,
            last_stop_depth_meter: 6.0,
            gas_switch_delay_min: 1,
            gas_switch_at_deco_stops: false,
        },
        gas_thresholds: GasThresholdSettings {
            po2_min_bar: 0.16,
            po2_max_bar: 1.65,
            bottom_gas_po2_mod_bar: 1.4,
            deco_gas_po2_mod_bar: 1.65,
            pn2_max_bar: 4.0,
            phe_max_bar: 13.0,
        },
        rebreather_setup: RebreatherSettings {
            mode: RebreatherMode::Oc,
            ccr_options: CcrOptions {
                default_setpoint_bar: 1.1,
                show_o2_sensor_values: false,
                show_ccr_setpoints: false,
                allow_oc_gas_as_diluent: false,
                gasplot_fraction: 0.3,
            },
        },
        planner_setup: PlannerSettings {
            show_warnings_for_isobaric_counterdiffusion: true,
            bottom_rmv_liter_per_min: Some(20.0),
            deco_rmv_liter_per_min: Some(15.0),
            bailout_rmv_liter_per_min: None,
            turn_pressure: TurnPressureSettings::default(),
            contingencies: ContingencySettings::default(),
        },
        gas_rack: vec![GasRackEntry {
            id: "cyl_default_01".to_string(),
            name: "Air".to_string(),
            f_o2: 0.21,
            f_he: 0.0,
            f_n2: 0.79,
            usage_type: GasUsageType::Bottom,
            switch_depth_meter: 0.0,
            max_operating_depth_meter: 54.0,
            is_diluent: true,
            is_bailout: false,
            tank_volume_liter: None,
            start_pressure_bar: None,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defines_the_native_planner_default_configuration() {
        let settings = default_global_settings();

        assert_eq!(settings.conservatism.gf_low, DEFAULT_GF_LOW);
        assert_eq!(settings.conservatism.gf_high, DEFAULT_GF_HIGH);
        assert_eq!(settings.rebreather_setup.mode, RebreatherMode::Oc);
        assert_eq!(settings.gas_thresholds.bottom_gas_po2_mod_bar, 1.4);
        assert_eq!(settings.gas_thresholds.deco_gas_po2_mod_bar, 1.65);
        assert_eq!(settings.gas_thresholds.po2_max_bar, 1.65);
        assert_eq!(settings.gas_rack.len(), 1);
        assert_eq!(settings.gas_rack[0].name, "Air");
        assert_eq!(settings.gas_rack[0].max_operating_depth_meter, 54.0);
    }

    #[test]
    fn migrates_the_legacy_shared_mod_po2_limit() {
        let settings = serde_json::from_value::<GasThresholdSettings>(serde_json::json!({
            "po2MinBar": 0.16,
            "po2MaxBar": 1.6,
            "pn2MaxBar": 4.0,
            "pheMaxBar": 13.0,
            "po2ModCalculationBar": 1.5
        }))
        .unwrap();

        assert_eq!(settings.bottom_gas_po2_mod_bar, 1.5);
        assert_eq!(settings.deco_gas_po2_mod_bar, 1.5);
        let serialized = serde_json::to_value(settings).unwrap();
        assert_eq!(serialized["bottomGasPo2ModBar"], 1.5);
        assert_eq!(serialized["decoGasPo2ModBar"], 1.5);
        assert!(serialized.get("po2ModCalculationBar").is_none());
    }

    #[test]
    fn serializes_elevation_altitude_mode_with_stable_contract_value() {
        assert_eq!(
            serde_json::to_value(AltitudeMode::Elevation).unwrap(),
            "elevation"
        );
    }

    #[test]
    fn deserializes_legacy_planner_and_gas_settings_without_cylinder_or_contingency_fields() {
        let mut serialized = serde_json::to_value(default_global_settings()).unwrap();
        let planner = serialized["plannerSetup"].as_object_mut().unwrap();
        planner.remove("turnPressure");
        planner.remove("contingencies");
        let gas = serialized["gasRack"][0].as_object_mut().unwrap();
        gas.remove("tankVolumeLiter");
        gas.remove("startPressureBar");

        let restored: GlobalSettings = serde_json::from_value(serialized).unwrap();
        assert_eq!(
            restored.planner_setup.turn_pressure,
            TurnPressureSettings::default()
        );
        assert_eq!(
            restored.planner_setup.contingencies,
            ContingencySettings::default()
        );
        assert!(restored.gas_rack[0].tank_volume_liter.is_none());
        assert!(restored.gas_rack[0].start_pressure_bar.is_none());
    }
}
