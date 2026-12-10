use serde::{Deserialize, Serialize};

use super::super::runtime::{RuntimeEvent, RuntimeExposure, TissueSnapshot};
use super::super::schedule::AscentSchedule;
use super::super::settings::GlobalSettings;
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

/// Total surface-equivalent open-circuit gas volume aggregated for one cylinder gas.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasVolumeTotal {
    /// Identifier of the open-circuit gas.
    pub gas_id: String,
    /// Cumulative surface-equivalent volume required in liters.
    pub surface_volume_liter: f64,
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
    /// Optional parallel open-circuit emergency bailout plan (populated in CCR mode when bailout gases are designated).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bailout_plan: Option<BailoutPlanResult>,
    /// Advisory operational and model-boundary warnings (e.g., ICD screening, CCR guardrails, equilibration notices).
    pub warnings: Vec<String>,
}
