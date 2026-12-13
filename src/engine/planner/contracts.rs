use serde::{Deserialize, Serialize};

use super::super::runtime::{RuntimeEvent, RuntimeExposure, TissueSnapshot};
use super::super::schedule::AscentSchedule;
use super::super::settings::{GlobalSettings, TurnPressureRule};
use super::super::units::MetricBaseUnits;

/// Complete input contract for [`crate::calculate_plan`] and [`crate::validate_plan_request`].
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DivePlanRequest {
    /// Global metric environment, conservatism, rate, threshold, CCR, and gas-rack settings.
    pub configuration: GlobalSettings,
    /// Planned bottom profile (single square level or explicit multi-level segments).
    pub dive_profile: SquareDiveProfileInput,
}

/// Primary bottom profile specification in metric units.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SquareDiveProfileInput {
    /// Primary target depth in meters (used directly when `segments` is `None`).
    pub target_depth_meter: f64,
    /// Bottom time in minutes (used directly when `segments` is `None`).
    pub bottom_time_min: f64,
    /// Identifier of the primary bottom gas or CCR diluent in `configuration.gas_rack`.
    pub gas_id: String,
    /// Optional explicit sequence of multi-level profile segments; overrides square fields when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<DiveProfileSegmentInput>>,
}

/// A single planned depth/duration segment in a multi-level dive profile.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiveProfileSegmentInput {
    /// Target constant depth for this segment in meters.
    pub target_depth_meter: f64,
    /// Planned duration of this segment in minutes.
    pub duration_min: f64,
    /// Identifier of the active breathing gas or CCR diluent from `configuration.gas_rack`.
    pub gas_id: String,
}

/// Parallel open-circuit emergency bailout schedule forked from the deepest CCR profile point.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BailoutPlanResult {
    /// Depth in meters where the emergency open-circuit bailout ascent begins.
    pub trigger_depth_meter: f64,
    /// Elapsed primary dive runtime in minutes when bailout is triggered.
    pub trigger_runtime_min: f64,
    /// Identifier of the active CCR diluent at the bailout trigger point.
    pub trigger_diluent_gas_id: String,
    /// Identifier of the open-circuit bailout bottom gas selected to initiate the emergency ascent.
    pub initial_bailout_gas_id: String,
    /// Calculated open-circuit bailout ascent schedule.
    pub ascent_schedule: AscentSchedule,
    /// Chronological runtime events from bailout trigger to surface.
    pub runtime_timeline: Vec<RuntimeEvent>,
    /// Per-event inspired gas partial pressure exposures along the bailout ascent.
    pub runtime_exposures: Vec<RuntimeExposure>,
    /// Tissue compartment and ceiling snapshots along the bailout ascent.
    pub tissue_snapshots: Vec<TissueSnapshot>,
    /// Optional surface-equivalent open-circuit gas consumption projection (when bailout RMV is configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gas_volume_plan: Option<BailoutGasVolumePlan>,
}

/// Surface-equivalent open-circuit gas volume consumed during a single bailout runtime event.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BailoutGasVolumeEvent {
    /// Zero-based index of the event in [`BailoutPlanResult::runtime_timeline`].
    pub event_index: usize,
    /// Classification of the runtime event.
    pub event_kind: super::super::runtime::RuntimeEventKind,
    /// Identifier of the open-circuit gas breathed during this event.
    pub gas_id: String,
    /// Event duration in minutes.
    pub duration_min: f64,
    /// Average hydrostatic ambient pressure during the event in bar.
    pub average_ambient_pressure_bar: f64,
    /// Consumed gas volume expressed in surface-equivalent liters.
    pub surface_volume_liter: f64,
}

/// Total surface-equivalent open-circuit bailout volume aggregated for one cylinder gas.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BailoutGasVolumeTotal {
    /// Identifier of the open-circuit bailout gas.
    pub gas_id: String,
    /// Cumulative surface-equivalent volume required in liters.
    pub surface_volume_liter: f64,
}

/// Open-circuit bailout gas consumption summary across the full emergency ascent.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BailoutGasVolumePlan {
    /// User-configured surface respiratory minute volume (`L/min`).
    pub rmv_liter_per_min: f64,
    /// Per-event gas volume breakdown.
    pub event_consumption: Vec<BailoutGasVolumeEvent>,
    /// Volume totals grouped by gas identifier.
    pub gas_totals: Vec<BailoutGasVolumeTotal>,
    /// Total surface-equivalent bailout gas volume across all cylinders in liters.
    pub total_surface_volume_liter: f64,
}

/// Surface-equivalent open-circuit gas volume consumed during a single runtime event.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasVolumeEvent {
    /// Zero-based index of the event in [`DivePlanResult::runtime_timeline`].
    pub event_index: usize,
    /// Classification of the runtime event.
    pub event_kind: super::super::runtime::RuntimeEventKind,
    /// Identifier of the open-circuit gas breathed during this event.
    pub gas_id: String,
    /// Surface respiratory minute volume applied to this event (`L/min`).
    pub rmv_liter_per_min: f64,
    /// Event duration in minutes.
    pub duration_min: f64,
    /// Average hydrostatic ambient pressure during the event in bar.
    pub average_ambient_pressure_bar: f64,
    /// Consumed gas volume expressed in surface-equivalent liters.
    pub surface_volume_liter: f64,
}

/// Gas adequacy status for a configured cylinder after accounting for consumption and reserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GasAdequacyStatus {
    /// Ending pressure remains at or above the effective reserve threshold.
    Sufficient,
    /// Tank covers planned dive consumption (`end > 0`), but dips below the effective reserve threshold.
    BelowReserve,
    /// Planned consumption exceeds total starting cylinder gas (`end <= 0`).
    Insufficient,
}

/// Which gas-management constraint produced the governing (most conservative) turn pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnPressureDriver {
    /// The selected pressure-fraction rule (Thirds, Fourths, or Sixths) governs.
    FractionRule,
    /// Minimum Gas (Rock Bottom) reserve requires a higher (more conservative) turn pressure.
    MinimumGas,
    /// The configured hard reserve floor (`reserve_floor_bar`) requires a higher turn pressure.
    ReserveFloor,
}

/// Optional cylinder pressure accounting attached to a [`GasVolumeTotal`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasCylinderAccounting {
    /// Physical internal water volume of the cylinder(s) in liters, if configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tank_volume_liter: Option<f64>,
    /// Starting cylinder fill pressure in bar, if configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_pressure_bar: Option<f64>,
    /// Total starting surface-equivalent gas available (`tank_volume * start_pressure`) in liters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_gas_volume_liter: Option<f64>,
    /// Projected pressure drop (`required_volume / tank_volume`) in bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consumed_pressure_bar: Option<f64>,
    /// Projected surfacing cylinder pressure (`start_pressure - consumed_pressure`) in bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ending_pressure_bar: Option<f64>,
    /// Reserve pressure threshold evaluated for this cylinder in bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserve_pressure_bar: Option<f64>,
    /// Adequacy classification when both tank volume and start pressure are configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adequacy_status: Option<GasAdequacyStatus>,
}

/// Open-circuit turn pressure and Minimum Gas (Rock Bottom) reserve calculation for the primary bottom gas.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnPressurePlan {
    /// Identifier of the primary bottom gas evaluated.
    pub bottom_gas_id: String,
    /// Maximum profile depth in meters used as the Minimum Gas emergency anchor.
    pub anchor_depth_meter: f64,
    /// Target depth in meters of the Minimum Gas ascent (deepest switch depth or `0.0` surface).
    pub ascent_target_depth_meter: f64,
    /// Configured turn pressure rule.
    pub rule: TurnPressureRule,
    /// Configured hard reserve floor in bar.
    pub reserve_floor_bar: f64,
    /// Configured physical internal tank volume in liters, if provided.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tank_volume_liter: Option<f64>,
    /// Configured starting fill pressure in bar, if provided.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_pressure_bar: Option<f64>,
    /// Emergency RMV (`bottom_rmv * min_gas_rmv_multiplier`) in `L/min`, if bottom RMV is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emergency_rmv_liter_per_min: Option<f64>,
    /// Problem-solving stabilization duration at anchor depth in minutes.
    pub problem_solving_min: f64,
    /// Minimum Gas surface-equivalent volume in liters, if bottom RMV is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum_gas_volume_liter: Option<f64>,
    /// Minimum Gas converted to cylinder pressure in bar, if bottom RMV and tank volume are configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum_gas_pressure_bar: Option<f64>,
    /// Effective reserve pressure (`max(minimum_gas_pressure_bar, reserve_floor_bar)`) in bar.
    pub effective_reserve_bar: f64,
    /// Turn pressure from the selected fraction rule (`2/3`, `3/4`, or `5/6` of start pressure), if applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fraction_turn_pressure_bar: Option<f64>,
    /// Turn pressure from half of usable gas above effective reserve, if start pressure is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_gas_turn_pressure_bar: Option<f64>,
    /// Governing (most conservative / highest) turn pressure in bar, if start pressure is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub governing_turn_pressure_bar: Option<f64>,
    /// Which constraint produced [`Self::governing_turn_pressure_bar`], if calculated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub governing_driver: Option<TurnPressureDriver>,
    /// Usable gas pressure above effective reserve (`max(0, start - effective_reserve)`) in bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usable_pressure_bar: Option<f64>,
    /// Planned bottom-gas pressure drop across the entire dive in bar, if RMV and tank volume are configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned_consumed_pressure_bar: Option<f64>,
    /// Projected surfacing bottom-gas pressure in bar, if RMV, tank volume, and start pressure are configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned_ending_pressure_bar: Option<f64>,
    /// Adequacy classification for the primary bottom cylinder, if RMV, tank volume, and start pressure are configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adequacy_status: Option<GasAdequacyStatus>,
}

/// Total surface-equivalent open-circuit gas volume aggregated for one cylinder gas.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasVolumeTotal {
    /// Identifier of the open-circuit gas.
    pub gas_id: String,
    /// Cumulative surface-equivalent volume required in liters.
    pub surface_volume_liter: f64,
    /// Optional cylinder pressure accounting when tank volume and/or starting pressure are configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cylinder: Option<GasCylinderAccounting>,
}

/// Open-circuit gas consumption summary across the full modeled dive timeline.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasVolumePlan {
    /// Surface respiratory minute volume applied to descent and bottom profile segments (`L/min`).
    pub bottom_rmv_liter_per_min: f64,
    /// Surface respiratory minute volume applied to ascent, switch delays, and deco stops (`L/min`).
    pub deco_rmv_liter_per_min: f64,
    /// Per-event gas volume breakdown.
    pub event_consumption: Vec<GasVolumeEvent>,
    /// Volume totals grouped by gas identifier in runtime encounter order.
    pub gas_totals: Vec<GasVolumeTotal>,
    /// Total surface-equivalent gas volume across all cylinders in liters.
    pub total_surface_volume_liter: f64,
}

/// Complete decompression calculation output returned by [`crate::calculate_plan`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DivePlanResult {
    /// Result status string (e.g., `"calculated"`).
    pub status: &'static str,
    /// Algorithm identifier (e.g., `"Buhlmann ZH-L16C"`).
    pub algorithm: &'static str,
    /// Number of modeled inert-gas tissue compartments (`16`).
    pub compartment_count: usize,
    /// Descriptor confirming metric base units for all numerical outputs.
    pub metric_base_units: MetricBaseUnits,
    /// Estimated no-decompression limit (NDL) in minutes for direct ascent, or `None` if unavailable.
    pub no_decompression_limit_min: Option<f64>,
    /// Calculated decompression stop and gas-switch ascent schedule.
    pub ascent_schedule: AscentSchedule,
    /// Chronological runtime events covering descent, profile segments, switches, stops, and ascent.
    pub runtime_timeline: Vec<RuntimeEvent>,
    /// Per-event ambient and inspired partial pressure exposures across `runtime_timeline`.
    pub runtime_exposures: Vec<RuntimeExposure>,
    /// 16-compartment tissue loading and ceiling checkpoints across the dive.
    pub tissue_snapshots: Vec<TissueSnapshot>,
    /// Optional surface-equivalent open-circuit gas consumption projection (populated in OC mode when RMV is configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gas_volume_plan: Option<GasVolumePlan>,
    /// Optional open-circuit turn pressure and Minimum Gas reserve summary for the primary bottom gas.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_pressure_plan: Option<TurnPressurePlan>,
    /// Optional parallel open-circuit emergency bailout plan (populated in CCR mode when bailout gases are designated).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bailout_plan: Option<BailoutPlanResult>,
    /// Advisory operational and model-boundary warnings (e.g., ICD screening, CCR guardrails, equilibration notices).
    pub warnings: Vec<String>,
}

/// One dive entry in a multi-dive repetitive day schedule.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepetitiveDiveInput {
    /// Surface interval in minutes breathing ambient air before this dive (`None` for Dive 1; `> 0` for Dive 2+).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_interval_min: Option<f64>,
    /// Bottom profile (single level or multi-level segments) for this dive.
    pub dive_profile: SquareDiveProfileInput,
}

/// Complete input contract for [`crate::calculate_repetitive_plan`].
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepetitiveDivePlanRequest {
    /// Shared environment, conservatism, rates, RMV, CCR, and gas-rack settings across the dive day.
    pub configuration: GlobalSettings,
    /// Ordered list of one or more successive dives in the day.
    pub dives: Vec<RepetitiveDiveInput>,
}

/// Calculated decompression, toxicity, and volume output for one dive in a repetitive day series.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepetitiveDiveOutput {
    /// One-based chronological dive number (`1`, `2`, `3`, ...).
    pub dive_number: usize,
    /// Surface interval in minutes preceding this dive (`0.0` for Dive 1).
    pub surface_interval_before_min: f64,
    /// Residual CNS% carried into the start of this dive after NOAA 90-minute surface decay.
    pub starting_cns_percent: f64,
    /// CNS% accrued during this dive alone.
    pub dive_cns_percent: f64,
    /// Cumulative CNS% upon surfacing from this dive.
    pub ending_cns_percent: f64,
    /// Cumulative daily pulmonary OTU accrued prior to this dive.
    pub starting_otu: f64,
    /// Pulmonary OTU accrued during this dive alone.
    pub dive_otu: f64,
    /// Cumulative daily pulmonary OTU upon surfacing from this dive.
    pub ending_otu: f64,
    /// Complete decompression plan result starting from the post-SI 16-compartment tissue state.
    pub plan: DivePlanResult,
}

/// Aggregated multi-dive repetitive day calculation returned by [`crate::calculate_repetitive_plan`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepetitiveDivePlanResult {
    /// Chronological per-dive calculation results.
    pub dives: Vec<RepetitiveDiveOutput>,
    /// Sum of individual dive runtimes in minutes (excluding surface intervals).
    pub total_dive_runtime_min: f64,
    /// Sum of all surface intervals between dives in minutes.
    pub total_surface_interval_min: f64,
    /// Peak ending CNS% reached across all dives in the day.
    pub peak_cns_percent: f64,
    /// Total cumulative pulmonary OTU accrued across all dives in the day.
    pub total_daily_otu: f64,
    /// Aggregated open-circuit gas totals across all dives in the day (when OC RMV is configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_gas_totals: Option<Vec<GasVolumeTotal>>,
    /// Total surface-equivalent open-circuit gas required across the entire day in liters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_surface_volume_liter: Option<f64>,
}
