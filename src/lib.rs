//! # Compartment 17 Decompression Calculation Core
//!
//! `c17-core` is a pure-Rust, zero-`unsafe` technical decompression calculation engine
//! implementing the Bühlmann ZH-L16C decompression algorithm with 16 inert-gas tissue
//! compartments, independent nitrogen and helium loading, Haldane constant-depth integration,
//! Schreiner linear-depth ramp integration, Erik Baker Gradient Factors, NOAA/Baker oxygen
//! toxicity integrals (`CNS%` / `OTU`), open-circuit and fixed-setpoint CCR modeling, and
//! parallel CCR open-circuit bailout schedules.
//!
//! > **Safety Disclaimer:** This crate is provided for research, education, and technical dive
//! > planning software development. Its outputs are **not** operationally validated dive guidance
//! > and have not been certified by any diving or medical authority. Decompression sickness and
//! > oxygen toxicity carry serious risks of injury or death. Always cross-verify plans against
//! > certified dive computers and established technical diving procedures.
//!
//! ## Metric Base Unit Contract
//!
//! All calculation inputs and outputs use metric base units:
//! - **Depth:** meters (`m`)
//! - **Pressure:** bar (`bar`)
//! - **Volume:** liters (`L`)
//! - **Temperature:** Celsius (`°C`)
//! - **Time:** minutes (`min`)
//!
//! Display unit conversions (Imperial or custom units) belong strictly to presentation layers.
//!
//! ## Quick Start
//!
//! ```
//! use c17_core::{
//!     calculate_plan, default_global_settings, DivePlanRequest, SquareDiveProfileInput,
//! };
//!
//! let request = DivePlanRequest {
//!     configuration: default_global_settings(),
//!     dive_profile: SquareDiveProfileInput {
//!         target_depth_meter: 30.0,
//!         bottom_time_min: 25.0,
//!         gas_id: "cyl_default_01".to_string(),
//!         segments: None,
//!     },
//! };
//!
//! let result = calculate_plan(request).expect("valid open-circuit air plan");
//! assert!(result.ascent_schedule.requires_decompression);
//! assert!(!result.ascent_schedule.decompression_stops.is_empty());
//! ```
//!
//! ## Core Entrypoints
//!
//! - [`calculate_plan`]: Main decompression engine entrypoint; produces schedules, ceiling tracks,
//!   tissue snapshots, oxygen exposure rows, open-circuit gas volume / turn-pressure summaries,
//!   and optional CCR bailout schedules.
//! - [`calculate_repetitive_plan`]: Multi-dive repetitive day calculator carrying 16-compartment
//!   residual N₂/He loading, NOAA 90-minute CNS% decay, and cumulative daily OTU across surface intervals.
//! - [`calculate_contingencies`], [`calculate_contingencies_from_snapshot`], and
//!   [`calculate_repetitive_dive_contingencies`]: What-If depth/time overrun and open-circuit Lost Gas
//!   contingency schedule generators.
//! - [`validate_plan_request`] and [`validate_repetitive_plan_request`]: Pre-calculation validators
//!   ensuring all physiological, gas-fraction, and mathematical bounds are satisfied.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod engine;

pub use engine::environment::{
    standard_surface_pressure_bar, MAX_STANDARD_ATMOSPHERE_ELEVATION_METER,
    MIN_STANDARD_ATMOSPHERE_ELEVATION_METER,
};
pub use engine::error::PlanError;
pub use engine::export::{
    build_external_profile_case_request, build_validation_packet, format_export_json,
    EXTERNAL_PROFILE_CASE_SCHEMA_VERSION, EXTERNAL_PROFILE_REQUIRED_OUTPUTS,
    VALIDATION_PACKET_SCHEMA_VERSION,
};
pub use engine::gas::{
    equivalent_narcotic_depth_meter, gas_po2_at_depth_bar, max_operating_depth_meter_for_po2,
    min_operating_depth_meter_for_po2,
};
pub use engine::planner::{
    calculate_contingencies, calculate_contingencies_from_snapshot, calculate_plan,
    calculate_repetitive_dive_contingencies, calculate_repetitive_plan, validate_plan_request,
    validate_repetitive_plan_request, BailoutGasVolumeEvent, BailoutGasVolumePlan,
    BailoutGasVolumeTotal, BailoutPlanResult, ContingencyCalculatedPlan, ContingencyCategory,
    ContingencyOutcome, ContingencyPlanResult, ContingencyScenarioKind, ContingencyScenarioResult,
    DivePlanRequest, DivePlanResult, DiveProfileSegmentInput, GasAdequacyStatus,
    GasCylinderAccounting, GasVolumeEvent, GasVolumePlan, GasVolumeTotal, RepetitiveDiveInput,
    RepetitiveDiveOutput, RepetitiveDivePlanRequest, RepetitiveDivePlanResult,
    SquareDiveProfileInput, TurnPressureDriver, TurnPressurePlan,
};
pub use engine::runtime::{
    RuntimeEvent, RuntimeEventKind, RuntimeExposure, RuntimeSetpointPoint,
    TissueCompartmentSnapshot, TissueSnapshot,
};
pub use engine::schedule::{AscentSchedule, DecompressionStop, GasSwitchEvent};
pub use engine::settings::{
    default_global_settings, AltitudeMode, AscentProfileSettings, CcrOptions, ConservatismSettings,
    ContingencySettings, EnvironmentSettings, GasRackEntry, GasThresholdSettings, GasUsageType,
    GlobalSettings, PlannerSettings, RateSettings, RebreatherMode, RebreatherSettings,
    TurnPressureRule, TurnPressureSettings,
};
pub use engine::toxicity::{
    build_oxygen_toxicity_projection, cns_percent_for_exposure, cns_percent_for_linear_exposure,
    decay_cns_percent_for_surface_interval, otu_for_exposure, otu_for_linear_exposure,
    OxygenToxicityPoint, OxygenToxicityProjection, CNS_SURFACE_HALF_TIME_MIN, OTU_ONE_DAY_LIMIT,
};
pub use engine::units::{
    MetricBaseUnits, BAR_PER_PSI, CUBIC_FEET_PER_LITER, FEET_PER_METER, KG_PER_POUND,
    METERS_PER_FOOT, METRIC_BASE_UNITS, POUNDS_PER_KILOGRAM, PSI_PER_BAR,
};
