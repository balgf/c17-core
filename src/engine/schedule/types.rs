use serde::Serialize;

use super::super::runtime::RuntimeEvent;

/// A required decompression stop hold on ascent.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecompressionStop {
    /// Stop depth in meters.
    pub depth_meter: f64,
    /// Required hold duration in whole minutes.
    pub duration_min: u32,
    /// Identifier of the active breathing gas or CCR diluent held during this stop.
    pub gas_id: String,
}

/// An open-circuit gas switch executed during ascent.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GasSwitchEvent {
    /// Depth in meters where the switch occurs.
    pub depth_meter: f64,
    /// Identifier of the previously breathed gas.
    pub from_gas_id: String,
    /// Identifier of the newly selected gas.
    pub to_gas_id: String,
    /// Additional switch-delay minutes held at `depth_meter`.
    pub delay_min: u32,
}

/// Calculated decompression ascent schedule from the final bottom segment to the surface.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AscentSchedule {
    /// `true` if one or more mandatory decompression stops were scheduled.
    pub requires_decompression: bool,
    /// Ordered list of scheduled decompression stops (deepest to shallowest).
    pub decompression_stops: Vec<DecompressionStop>,
    /// Ordered list of open-circuit gas switches performed during ascent.
    pub gas_switches: Vec<GasSwitchEvent>,
    /// Sum of all decompression stop durations in whole minutes.
    pub total_decompression_stop_time_min: u32,
    /// Sum of all open-circuit gas-switch delay durations in whole minutes.
    pub total_gas_switch_delay_time_min: u32,
    /// Total ascent time (TTS) in minutes, including travel, stops, and gas-switch delays.
    pub total_ascent_time_min: f64,
    /// Final depth reached at completion of the schedule in meters (`0.0` at surface).
    pub final_depth_meter: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiveProfileSegment {
    pub target_depth_meter: f64,
    pub duration_min: f64,
    pub gas_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedProfileAscent {
    pub ascent_schedule: AscentSchedule,
    pub runtime_timeline: Vec<RuntimeEvent>,
}
