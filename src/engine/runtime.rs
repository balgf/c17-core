use serde::Serialize;

use super::algorithm::buhlmann::COMPARTMENT_COUNT;
use super::ceiling::tissue_ceiling;
#[cfg(test)]
use super::gas::surface_air_inspired_pressures;
use super::gas::{
    ccr_setpoint_transition_depths_meter, gas_po2_at_depth_bar, inspired_inert_gas_pressures,
    modeled_gas_pressures, modeled_inspired_inert_gas_pressures, selected_gas,
};
use super::helpers::{segment_duration_min, tissues_allow_depth};
use super::settings::{GasRackEntry, GasUsageType, GlobalSettings, RebreatherMode};
#[cfg(test)]
use super::tissue::surface_equilibrium;
use super::tissue::{update_constant_depth, update_modeled_linear_depth, TissueState};

const DEPTH_TOLERANCE_METER: f64 = 1e-9;
const MAX_PROFILE_TRANSITION_HOLD_TIME_MIN: u32 = 720;

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeProfileSegment {
    pub target_depth_meter: f64,
    pub duration_min: f64,
    pub gas_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProfileRuntime {
    pub initial_gas_id: String,
    pub final_depth_meter: f64,
    pub final_gas_id: String,
    pub events: Vec<RuntimeEvent>,
}

/// Category tag describing a [`RuntimeEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeEventKind {
    /// Initial descent from the surface to the first profile segment depth.
    Descent,
    /// Depth change between consecutive multi-level profile segments.
    ProfileTransition,
    /// Constant-depth hold during a configured bottom profile segment.
    ConstantDepthSegment,
    /// Vertical ascent segment between depths or from the final stop to the surface.
    Ascent,
    /// Instantaneous open-circuit breathing gas change at a switch depth.
    GasSwitch,
    /// Stationary delay held at a gas-switch depth after switching gases.
    GasSwitchDelay,
    /// Mandatory decompression stop hold at a constant depth.
    DecoStopHold,
}

/// Inert-gas loading snapshot for one Bühlmann ZH-L16C tissue compartment.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TissueCompartmentSnapshot {
    /// One-based compartment number (`1..=16`).
    pub compartment_number: usize,
    /// Dissolved nitrogen tension in bar.
    pub nitrogen_bar: f64,
    /// Dissolved helium tension in bar.
    pub helium_bar: f64,
    /// Combined dissolved inert-gas tension (`nitrogen_bar + helium_bar`) in bar.
    pub total_inert_gas_bar: f64,
}

/// Full 16-compartment tissue loading and decompression ceiling checkpoint at a point in runtime.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TissueSnapshot {
    /// Cumulative elapsed dive runtime in minutes at this checkpoint.
    pub runtime_min: f64,
    /// Diver depth in meters at this checkpoint.
    pub depth_meter: f64,
    /// Zero-based index of the preceding [`RuntimeEvent`], or `None` for the initial surface state.
    pub event_index: Option<usize>,
    /// Kind of the preceding [`RuntimeEvent`], or `None` for the initial surface state.
    pub event_kind: Option<RuntimeEventKind>,
    /// Gradient factor applied when computing [`Self::ceiling_depth_meter`] (`gf_low..=gf_high`).
    pub ceiling_gradient_factor: f64,
    /// One-based index (`1..=16`) of the controlling (leading) compartment with the deepest ceiling.
    pub leading_compartment_number: usize,
    /// Current decompression ceiling depth in meters (`0.0` if surfacing is tolerated).
    pub ceiling_depth_meter: f64,
    /// Minimum tolerated ambient pressure in bar for the leading compartment at `ceiling_gradient_factor`.
    pub tolerated_ambient_pressure_bar: f64,
    /// Individual inert-gas tensions across all 16 compartments.
    pub compartments: Vec<TissueCompartmentSnapshot>,
}

/// Ambient and inspired gas partial pressure exposure recorded for a single [`RuntimeEvent`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeExposure {
    /// Zero-based index of the corresponding event in the runtime timeline.
    pub event_index: usize,
    /// Classification of the runtime event.
    pub event_kind: RuntimeEventKind,
    /// Active breathing mode (`Oc` or `Ccr`) during this event.
    pub mode: RebreatherMode,
    /// Identifier of the active open-circuit cylinder or CCR diluent gas.
    pub gas_id: String,
    /// Identifier of the CCR diluent gas when `mode == RebreatherMode::Ccr`.
    pub diluent_gas_id: Option<String>,
    /// Effective modeled CCR loop oxygen setpoint in bar (if CCR).
    pub setpoint_bar: Option<f64>,
    /// User-configured target CCR setpoint in bar before shallow/hyperoxic guardrails (if CCR).
    pub configured_setpoint_bar: Option<f64>,
    /// Raw diluent oxygen partial pressure at `exposure_depth_meter` in bar (if CCR).
    pub diluent_oxygen_bar: Option<f64>,
    /// `true` when ambient pressure is too shallow to reach the configured CCR setpoint and raw diluent is used.
    pub shallow_diluent_fallback_active: bool,
    /// `true` when raw diluent `pO2` exceeds the configured CCR setpoint and becomes the loop oxygen floor.
    pub hyperoxic_diluent_intercepted: bool,
    /// Piece-wise effective CCR setpoint profile across moving segments.
    pub setpoint_profile: Vec<RuntimeSetpointPoint>,
    /// Maximum depth in meters experienced during this event.
    pub exposure_depth_meter: f64,
    /// Event duration in minutes, or `None` for instantaneous events.
    pub duration_min: Option<f64>,
    /// Maximum hydrostatic ambient pressure in bar during this event.
    pub ambient_pressure_bar: f64,
    /// Dry-gas inspired pressure (`ambient_pressure_bar - lung_vapor_pressure_bar`) in bar.
    pub inspired_pressure_bar: f64,
    /// Peak inspired oxygen partial pressure in bar during this event.
    pub oxygen_bar: f64,
    /// Inspired oxygen partial pressure at the start of the event in bar.
    pub start_oxygen_bar: f64,
    /// Inspired oxygen partial pressure at the end of the event in bar.
    pub end_oxygen_bar: f64,
    /// Minimum inspired oxygen partial pressure across the event in bar (used for hypoxia screening).
    pub min_oxygen_bar: f64,
    /// Peak inspired nitrogen partial pressure in bar during this event.
    pub nitrogen_bar: f64,
    /// Peak inspired helium partial pressure in bar during this event.
    pub helium_bar: f64,
}

/// Sample point along a modeled CCR loop oxygen setpoint trajectory.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSetpointPoint {
    /// Elapsed time in minutes from the start of the event.
    pub elapsed_time_min: f64,
    /// Depth in meters at this point.
    pub depth_meter: f64,
    /// Effective modeled loop oxygen partial pressure in bar.
    pub oxygen_bar: f64,
    /// Whether shallow raw-diluent fallback is active at this point.
    pub shallow_diluent_fallback_active: bool,
    /// Whether hyperoxic raw-diluent interception is active at this point.
    pub hyperoxic_diluent_intercepted: bool,
}

/// Chronological segment or transition emitted in a dive plan's runtime timeline.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RuntimeEvent {
    /// Initial descent from `start_depth_meter` to `end_depth_meter`.
    Descent {
        /// Starting depth in meters.
        start_depth_meter: f64,
        /// Ending depth in meters.
        end_depth_meter: f64,
        /// Duration of the descent in minutes.
        duration_min: f64,
        /// Active breathing gas or CCR diluent identifier.
        gas_id: String,
    },
    /// Depth transition between consecutive multi-level profile segments.
    ProfileTransition {
        /// Starting depth in meters.
        start_depth_meter: f64,
        /// Ending depth in meters.
        end_depth_meter: f64,
        /// Duration of the transition in minutes.
        duration_min: f64,
        /// Active breathing gas or CCR diluent identifier.
        gas_id: String,
    },
    /// Constant-depth hold during a configured profile segment.
    ConstantDepthSegment {
        /// Constant holding depth in meters.
        depth_meter: f64,
        /// Duration of the hold in minutes.
        duration_min: f64,
        /// Active breathing gas or CCR diluent identifier.
        gas_id: String,
    },
    /// Vertical ascent leg between stops or from the last stop to the surface.
    Ascent {
        /// Starting (deeper) depth in meters.
        start_depth_meter: f64,
        /// Ending (shallower) depth in meters.
        end_depth_meter: f64,
        /// Duration of the ascent leg in minutes.
        duration_min: f64,
        /// Active breathing gas or CCR diluent identifier.
        gas_id: String,
    },
    /// Instantaneous open-circuit breathing gas switch at `depth_meter`.
    GasSwitch {
        /// Depth in meters where the switch occurs.
        depth_meter: f64,
        /// Previously breathed gas identifier.
        from_gas_id: String,
        /// Newly selected gas identifier.
        to_gas_id: String,
    },
    /// Stationary pause held at a gas-switch depth following a [`RuntimeEvent::GasSwitch`].
    GasSwitchDelay {
        /// Depth in meters where the pause is held.
        depth_meter: f64,
        /// Delay duration in whole minutes.
        duration_min: u32,
        /// Active breathing gas identifier during the pause.
        gas_id: String,
    },
    /// Mandatory decompression stop held at `depth_meter`.
    DecoStopHold {
        /// Stop depth in meters.
        depth_meter: f64,
        /// Stop duration in whole minutes.
        duration_min: u32,
        /// Active breathing gas or CCR diluent identifier.
        gas_id: String,
    },
}

impl RuntimeEvent {
    /// Returns the [`RuntimeEventKind`] discriminant corresponding to this event.
    pub fn kind(&self) -> RuntimeEventKind {
        match self {
            RuntimeEvent::Descent { .. } => RuntimeEventKind::Descent,
            RuntimeEvent::ProfileTransition { .. } => RuntimeEventKind::ProfileTransition,
            RuntimeEvent::ConstantDepthSegment { .. } => RuntimeEventKind::ConstantDepthSegment,
            RuntimeEvent::Ascent { .. } => RuntimeEventKind::Ascent,
            RuntimeEvent::GasSwitch { .. } => RuntimeEventKind::GasSwitch,
            RuntimeEvent::GasSwitchDelay { .. } => RuntimeEventKind::GasSwitchDelay,
            RuntimeEvent::DecoStopHold { .. } => RuntimeEventKind::DecoStopHold,
        }
    }
}

#[cfg(test)]
pub fn build_profile_runtime(
    configuration: &GlobalSettings,
    segments: &[RuntimeProfileSegment],
) -> Option<ProfileRuntime> {
    let surface_inspired = surface_air_inspired_pressures(&configuration.environment);
    build_profile_runtime_from_tissues(
        configuration,
        segments,
        surface_equilibrium(surface_inspired),
    )
}

pub fn build_profile_runtime_from_tissues(
    configuration: &GlobalSettings,
    segments: &[RuntimeProfileSegment],
    initial_tissues: TissueState,
) -> Option<ProfileRuntime> {
    let first_segment = segments.first()?;
    let initial_gas = selected_gas(configuration, &first_segment.gas_id)?;
    let mut events = Vec::new();
    let mut tissues = initial_tissues;
    let mut current_depth_meter = 0.0;
    let mut current_gas = initial_gas;

    for (segment_index, segment) in segments.iter().enumerate() {
        let segment_gas = selected_gas(configuration, &segment.gas_id)?;
        let is_initial_descent = segment_index == 0
            && current_depth_meter <= DEPTH_TOLERANCE_METER
            && segment.target_depth_meter > current_depth_meter + DEPTH_TOLERANCE_METER;
        let transition_legs = plan_profile_transition_legs(
            configuration,
            current_depth_meter,
            segment.target_depth_meter,
            current_gas,
            segment_gas,
        );
        let mut total_travel_duration_min = 0.0;

        for leg in transition_legs {
            let leg_duration_min = profile_transition_duration_min(
                leg.start_depth_meter,
                leg.end_depth_meter,
                configuration,
            );
            if leg_duration_min <= 0.0 {
                continue;
            }

            if leg.gas.id != current_gas.id {
                events.push(RuntimeEvent::GasSwitch {
                    depth_meter: leg.start_depth_meter,
                    from_gas_id: current_gas.id.clone(),
                    to_gas_id: leg.gas.id.clone(),
                });
                current_gas = leg.gas;
            }

            let transition_step = ProfileTransitionStep {
                current_depth_meter: leg.start_depth_meter,
                target_depth_meter: leg.end_depth_meter,
                travel_duration_min: leg_duration_min,
                transition_gas: current_gas,
                use_descent_event: is_initial_descent,
            };
            tissues = add_profile_transition_runtime(
                configuration,
                tissues,
                &transition_step,
                &mut events,
            )?;
            total_travel_duration_min += leg_duration_min;
        }

        if segment_gas.id != current_gas.id {
            events.push(RuntimeEvent::GasSwitch {
                depth_meter: segment.target_depth_meter,
                from_gas_id: current_gas.id.clone(),
                to_gas_id: segment_gas.id.clone(),
            });
            current_gas = segment_gas;
        }

        let constant_depth_duration_min = if segment_index == 0
            && configuration.rates.include_descent_in_bottom_time
            && segment.target_depth_meter > 0.0
        {
            (segment.duration_min - total_travel_duration_min).max(0.0)
        } else {
            segment.duration_min
        };
        let constant_depth_event = RuntimeEvent::ConstantDepthSegment {
            depth_meter: segment.target_depth_meter,
            duration_min: constant_depth_duration_min,
            gas_id: segment_gas.id.clone(),
        };
        tissues = apply_runtime_event(configuration, tissues, &constant_depth_event)?;
        events.push(constant_depth_event);
        current_depth_meter = segment.target_depth_meter;
    }

    Some(ProfileRuntime {
        initial_gas_id: initial_gas.id.clone(),
        final_depth_meter: current_depth_meter,
        final_gas_id: current_gas.id.clone(),
        events,
    })
}

struct ProfileTransitionStep<'a> {
    current_depth_meter: f64,
    target_depth_meter: f64,
    travel_duration_min: f64,
    transition_gas: &'a GasRackEntry,
    use_descent_event: bool,
}

fn add_profile_transition_runtime(
    configuration: &GlobalSettings,
    mut tissues: TissueState,
    step: &ProfileTransitionStep<'_>,
    events: &mut Vec<RuntimeEvent>,
) -> Option<TissueState> {
    if step.target_depth_meter < step.current_depth_meter - DEPTH_TOLERANCE_METER {
        let mut hold_time_min = 0;

        while !profile_transition_allows_depth(
            configuration,
            tissues,
            step.current_depth_meter,
            step.target_depth_meter,
            step.travel_duration_min,
            step.transition_gas,
        )? {
            if hold_time_min >= MAX_PROFILE_TRANSITION_HOLD_TIME_MIN {
                return None;
            }

            let hold_event = RuntimeEvent::DecoStopHold {
                depth_meter: step.current_depth_meter,
                duration_min: 1,
                gas_id: step.transition_gas.id.clone(),
            };
            tissues = apply_runtime_event(configuration, tissues, &hold_event)?;
            events.push(hold_event);
            hold_time_min += 1;
        }
    }

    let transition_event = if step.use_descent_event {
        RuntimeEvent::Descent {
            start_depth_meter: step.current_depth_meter,
            end_depth_meter: step.target_depth_meter,
            duration_min: step.travel_duration_min,
            gas_id: step.transition_gas.id.clone(),
        }
    } else {
        profile_transition_event(
            step.current_depth_meter,
            step.target_depth_meter,
            step.travel_duration_min,
            &step.transition_gas.id,
        )
    };

    tissues = apply_runtime_event(configuration, tissues, &transition_event)?;
    events.push(transition_event);

    Some(tissues)
}

fn profile_transition_allows_depth(
    configuration: &GlobalSettings,
    tissues: TissueState,
    current_depth_meter: f64,
    target_depth_meter: f64,
    travel_duration_min: f64,
    transition_gas: &GasRackEntry,
) -> Option<bool> {
    let transition_event = profile_transition_event(
        current_depth_meter,
        target_depth_meter,
        travel_duration_min,
        &transition_gas.id,
    );
    let candidate_tissues = apply_runtime_event(configuration, tissues, &transition_event)?;

    Some(tissues_allow_depth(
        &candidate_tissues,
        target_depth_meter,
        configuration.conservatism.gf_high,
        &configuration.environment,
    ))
}

pub fn apply_profile_runtime_from_tissues(
    configuration: &GlobalSettings,
    profile_runtime: &ProfileRuntime,
    initial_tissues: TissueState,
) -> Option<TissueState> {
    let _initial_gas = selected_gas(configuration, &profile_runtime.initial_gas_id)?;
    let mut tissues = initial_tissues;

    for event in &profile_runtime.events {
        tissues = apply_runtime_event(configuration, tissues, event)?;
    }

    Some(tissues)
}

pub(crate) fn build_tissue_snapshots_from_state(
    configuration: &GlobalSettings,
    initial_tissues: TissueState,
    initial_depth_meter: f64,
    initial_runtime_min: f64,
    events: &[RuntimeEvent],
) -> Option<Vec<TissueSnapshot>> {
    let mut tissues = initial_tissues;
    let mut runtime_min = initial_runtime_min;
    let mut depth_meter = initial_depth_meter;
    let mut snapshots = vec![tissue_snapshot(
        configuration,
        tissues,
        runtime_min,
        depth_meter,
        None,
    )];

    for (event_index, event) in events.iter().enumerate() {
        tissues = apply_runtime_event(configuration, tissues, event)?;
        runtime_min += event_duration_min(event);
        depth_meter = event_depth_meter(event);
        snapshots.push(tissue_snapshot(
            configuration,
            tissues,
            runtime_min,
            depth_meter,
            Some((event_index, event.kind())),
        ));
    }

    Some(snapshots)
}

pub(crate) fn total_runtime_min(events: &[RuntimeEvent]) -> f64 {
    events.iter().map(event_duration_min).sum()
}

pub(crate) fn post_bottom_events(events: &[RuntimeEvent]) -> &[RuntimeEvent] {
    let last_bottom_index = events.iter().rposition(|event| {
        matches!(
            event.kind(),
            RuntimeEventKind::Descent
                | RuntimeEventKind::ConstantDepthSegment
                | RuntimeEventKind::ProfileTransition
        )
    });

    match last_bottom_index {
        Some(index) => &events[index + 1..],
        None => events,
    }
}

pub fn build_runtime_exposures(
    configuration: &GlobalSettings,
    events: &[RuntimeEvent],
) -> Option<Vec<RuntimeExposure>> {
    events
        .iter()
        .enumerate()
        .map(|(event_index, event)| {
            let gas_id = event_exposure_gas_id(event);
            let gas = selected_gas(configuration, gas_id)?;
            let exposure_depth_meter = event_exposure_depth_meter(event);
            let (start_depth_meter, end_depth_meter) = event_depth_endpoints(event);
            let pressures = modeled_gas_pressures(configuration, gas, exposure_depth_meter);
            let setpoint_profile = build_event_setpoint_profile(configuration, gas, event);
            let (start_oxygen_bar, end_oxygen_bar, min_oxygen_bar) =
                match configuration.rebreather_setup.mode {
                    RebreatherMode::Oc => {
                        let start_oxygen =
                            modeled_gas_pressures(configuration, gas, start_depth_meter.max(0.0))
                                .oxygen_bar;
                        let end_oxygen =
                            modeled_gas_pressures(configuration, gas, end_depth_meter.max(0.0))
                                .oxygen_bar;
                        (start_oxygen, end_oxygen, start_oxygen.min(end_oxygen))
                    }
                    RebreatherMode::Ccr => {
                        let start_oxygen = setpoint_profile
                            .first()
                            .map_or(pressures.oxygen_bar, |point| point.oxygen_bar);
                        let end_oxygen = setpoint_profile
                            .last()
                            .map_or(pressures.oxygen_bar, |point| point.oxygen_bar);
                        let min_oxygen = setpoint_profile
                            .iter()
                            .map(|point| point.oxygen_bar)
                            .fold(pressures.oxygen_bar, f64::min);
                        (start_oxygen, end_oxygen, min_oxygen)
                    }
                };
            let diluent_gas_id = match configuration.rebreather_setup.mode {
                RebreatherMode::Oc => None,
                RebreatherMode::Ccr => Some(gas.id.clone()),
            };

            Some(RuntimeExposure {
                event_index,
                event_kind: event.kind(),
                mode: configuration.rebreather_setup.mode,
                gas_id: gas.id.clone(),
                diluent_gas_id,
                setpoint_bar: pressures.setpoint_bar,
                configured_setpoint_bar: pressures.configured_setpoint_bar,
                diluent_oxygen_bar: pressures.diluent_oxygen_bar,
                shallow_diluent_fallback_active: pressures.shallow_diluent_fallback_active
                    || setpoint_profile
                        .iter()
                        .any(|point| point.shallow_diluent_fallback_active),
                hyperoxic_diluent_intercepted: pressures.hyperoxic_diluent_intercepted
                    || setpoint_profile
                        .iter()
                        .any(|point| point.hyperoxic_diluent_intercepted),
                setpoint_profile,
                exposure_depth_meter,
                duration_min: event_exposure_duration_min(event),
                ambient_pressure_bar: pressures.ambient_pressure_bar,
                inspired_pressure_bar: pressures.inspired_pressure_bar,
                oxygen_bar: pressures.oxygen_bar,
                start_oxygen_bar,
                end_oxygen_bar,
                min_oxygen_bar,
                nitrogen_bar: pressures.nitrogen_bar,
                helium_bar: pressures.helium_bar,
            })
        })
        .collect()
}

fn build_event_setpoint_profile(
    configuration: &GlobalSettings,
    gas: &GasRackEntry,
    event: &RuntimeEvent,
) -> Vec<RuntimeSetpointPoint> {
    if !matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return Vec::new();
    }

    let (start_depth_meter, end_depth_meter) = event_depth_endpoints(event);
    let duration_min = event_exposure_duration_min(event).unwrap_or(0.0);
    let depth_change_meter = (start_depth_meter - end_depth_meter).abs();

    if duration_min <= 0.0 || depth_change_meter <= DEPTH_TOLERANCE_METER {
        let mut points = Vec::with_capacity(2);
        append_runtime_setpoint_point(
            &mut points,
            runtime_setpoint_point(configuration, gas, start_depth_meter, 0.0, false),
        );
        if duration_min > 0.0 {
            append_runtime_setpoint_point(
                &mut points,
                runtime_setpoint_point(configuration, gas, end_depth_meter, duration_min, false),
            );
        }
        return points;
    }

    let minimum_depth_meter = start_depth_meter.min(end_depth_meter);
    let maximum_depth_meter = start_depth_meter.max(end_depth_meter);
    let mut transition_depths = ccr_setpoint_transition_depths_meter(configuration, gas)
        .into_iter()
        .filter(|depth_meter| {
            *depth_meter > minimum_depth_meter + DEPTH_TOLERANCE_METER
                && *depth_meter < maximum_depth_meter - DEPTH_TOLERANCE_METER
        })
        .collect::<Vec<_>>();
    if end_depth_meter < start_depth_meter {
        transition_depths.reverse();
    }

    let mut partition_depths = Vec::with_capacity(transition_depths.len() + 2);
    partition_depths.push(start_depth_meter);
    partition_depths.extend(transition_depths);
    partition_depths.push(end_depth_meter);

    let mut points = Vec::with_capacity(partition_depths.len() * 2);
    for interval in partition_depths.windows(2) {
        let interval_start_depth_meter = interval[0];
        let interval_end_depth_meter = interval[1];
        let midpoint_depth_meter = (interval_start_depth_meter + interval_end_depth_meter) / 2.0;
        let uses_raw_diluent = modeled_gas_pressures(configuration, gas, midpoint_depth_meter)
            .shallow_diluent_fallback_active;
        let elapsed_at = |depth_meter: f64| {
            duration_min * (depth_meter - start_depth_meter).abs() / depth_change_meter
        };

        append_runtime_setpoint_point(
            &mut points,
            runtime_setpoint_point(
                configuration,
                gas,
                interval_start_depth_meter,
                elapsed_at(interval_start_depth_meter),
                uses_raw_diluent,
            ),
        );
        append_runtime_setpoint_point(
            &mut points,
            runtime_setpoint_point(
                configuration,
                gas,
                interval_end_depth_meter,
                elapsed_at(interval_end_depth_meter),
                uses_raw_diluent,
            ),
        );
    }

    points
}

fn runtime_setpoint_point(
    configuration: &GlobalSettings,
    gas: &GasRackEntry,
    depth_meter: f64,
    elapsed_time_min: f64,
    force_raw_diluent: bool,
) -> RuntimeSetpointPoint {
    if force_raw_diluent {
        let ambient_pressure_bar =
            inspired_inert_gas_pressures(depth_meter, &configuration.environment, gas)
                .ambient_pressure_bar;
        return RuntimeSetpointPoint {
            elapsed_time_min,
            depth_meter,
            oxygen_bar: ambient_pressure_bar * gas.f_o2,
            shallow_diluent_fallback_active: true,
            hyperoxic_diluent_intercepted: false,
        };
    }

    let pressures = modeled_gas_pressures(configuration, gas, depth_meter);
    RuntimeSetpointPoint {
        elapsed_time_min,
        depth_meter,
        oxygen_bar: pressures.oxygen_bar,
        shallow_diluent_fallback_active: pressures.shallow_diluent_fallback_active,
        hyperoxic_diluent_intercepted: pressures.hyperoxic_diluent_intercepted,
    }
}

fn append_runtime_setpoint_point(
    points: &mut Vec<RuntimeSetpointPoint>,
    point: RuntimeSetpointPoint,
) {
    let is_duplicate = points.last().is_some_and(|last| {
        (last.elapsed_time_min - point.elapsed_time_min).abs() <= DEPTH_TOLERANCE_METER
            && (last.depth_meter - point.depth_meter).abs() <= DEPTH_TOLERANCE_METER
            && (last.oxygen_bar - point.oxygen_bar).abs() <= DEPTH_TOLERANCE_METER
            && last.shallow_diluent_fallback_active == point.shallow_diluent_fallback_active
            && last.hyperoxic_diluent_intercepted == point.hyperoxic_diluent_intercepted
    });

    if !is_duplicate {
        points.push(point);
    }
}

pub fn apply_runtime_event(
    configuration: &GlobalSettings,
    tissues: TissueState,
    event: &RuntimeEvent,
) -> Option<TissueState> {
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
        } => {
            let gas = selected_gas(configuration, gas_id)?;
            Some(update_modeled_linear_depth(
                tissues,
                configuration,
                gas,
                *start_depth_meter,
                *end_depth_meter,
                *duration_min,
            ))
        }
        RuntimeEvent::ConstantDepthSegment {
            depth_meter,
            duration_min,
            gas_id,
        } => {
            apply_constant_depth_event(configuration, tissues, *depth_meter, *duration_min, gas_id)
        }
        RuntimeEvent::GasSwitch { .. } => Some(tissues),
        RuntimeEvent::GasSwitchDelay {
            depth_meter,
            duration_min,
            gas_id,
        }
        | RuntimeEvent::DecoStopHold {
            depth_meter,
            duration_min,
            gas_id,
        } => apply_constant_depth_event(
            configuration,
            tissues,
            *depth_meter,
            f64::from(*duration_min),
            gas_id,
        ),
    }
}

fn tissue_snapshot(
    configuration: &GlobalSettings,
    tissues: TissueState,
    runtime_min: f64,
    depth_meter: f64,
    event: Option<(usize, RuntimeEventKind)>,
) -> TissueSnapshot {
    let ceiling = tissue_ceiling(
        &tissues,
        configuration.environment.surface_pressure_bar,
        configuration.environment.water_density_kg_l,
        configuration.conservatism.gf_high,
    );
    let (event_index, event_kind) = match event {
        Some((index, kind)) => (Some(index), Some(kind)),
        None => (None, None),
    };

    TissueSnapshot {
        runtime_min,
        depth_meter,
        event_index,
        event_kind,
        ceiling_gradient_factor: configuration.conservatism.gf_high,
        leading_compartment_number: ceiling.controlling_compartment_index + 1,
        ceiling_depth_meter: ceiling.depth_meter,
        tolerated_ambient_pressure_bar: ceiling.tolerated_ambient_pressure_bar,
        compartments: (0..COMPARTMENT_COUNT)
            .map(|index| {
                let compartment = tissues.compartments[index];

                TissueCompartmentSnapshot {
                    compartment_number: index + 1,
                    nitrogen_bar: compartment.nitrogen_bar,
                    helium_bar: compartment.helium_bar,
                    total_inert_gas_bar: compartment.nitrogen_bar + compartment.helium_bar,
                }
            })
            .collect(),
    }
}

fn event_duration_min(event: &RuntimeEvent) -> f64 {
    match event {
        RuntimeEvent::Descent { duration_min, .. }
        | RuntimeEvent::ProfileTransition { duration_min, .. }
        | RuntimeEvent::ConstantDepthSegment { duration_min, .. }
        | RuntimeEvent::Ascent { duration_min, .. } => *duration_min,
        RuntimeEvent::GasSwitch { .. } => 0.0,
        RuntimeEvent::GasSwitchDelay { duration_min, .. }
        | RuntimeEvent::DecoStopHold { duration_min, .. } => f64::from(*duration_min),
    }
}

fn event_depth_meter(event: &RuntimeEvent) -> f64 {
    match event {
        RuntimeEvent::Descent {
            end_depth_meter, ..
        }
        | RuntimeEvent::ProfileTransition {
            end_depth_meter, ..
        }
        | RuntimeEvent::Ascent {
            end_depth_meter, ..
        } => *end_depth_meter,
        RuntimeEvent::ConstantDepthSegment { depth_meter, .. }
        | RuntimeEvent::GasSwitch { depth_meter, .. }
        | RuntimeEvent::GasSwitchDelay { depth_meter, .. }
        | RuntimeEvent::DecoStopHold { depth_meter, .. } => *depth_meter,
    }
    .max(0.0)
}

struct ProfileTransitionLeg<'a> {
    start_depth_meter: f64,
    end_depth_meter: f64,
    gas: &'a GasRackEntry,
}

fn plan_profile_transition_legs<'a>(
    configuration: &'a GlobalSettings,
    start_depth_meter: f64,
    end_depth_meter: f64,
    current_gas: &'a GasRackEntry,
    destination_gas: &'a GasRackEntry,
) -> Vec<ProfileTransitionLeg<'a>> {
    if (end_depth_meter - start_depth_meter).abs() <= DEPTH_TOLERANCE_METER {
        return Vec::new();
    }

    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return vec![ProfileTransitionLeg {
            start_depth_meter,
            end_depth_meter,
            gas: destination_gas,
        }];
    }

    let shallow_depth_meter = start_depth_meter.min(end_depth_meter);
    let deep_depth_meter = start_depth_meter.max(end_depth_meter);
    let single_gas = active_profile_transition_gas(
        configuration,
        start_depth_meter,
        end_depth_meter,
        destination_gas,
    );
    if single_gas.id != destination_gas.id {
        return vec![ProfileTransitionLeg {
            start_depth_meter,
            end_depth_meter,
            gas: single_gas,
        }];
    }

    let mut split_depths = Vec::new();
    for gas in &configuration.gas_rack {
        if matches!(gas.usage_type, GasUsageType::Travel) {
            let handoff_depth_meter = gas.switch_depth_meter.min(gas.max_operating_depth_meter);
            if handoff_depth_meter > shallow_depth_meter + DEPTH_TOLERANCE_METER
                && handoff_depth_meter < deep_depth_meter - DEPTH_TOLERANCE_METER
            {
                split_depths.push(handoff_depth_meter);
            }
        }
    }

    if end_depth_meter < start_depth_meter
        && destination_gas.max_operating_depth_meter > shallow_depth_meter + DEPTH_TOLERANCE_METER
        && destination_gas.max_operating_depth_meter < deep_depth_meter - DEPTH_TOLERANCE_METER
    {
        split_depths.push(destination_gas.max_operating_depth_meter);
    }

    if end_depth_meter > start_depth_meter
        && gas_po2_at_depth_bar(
            start_depth_meter,
            &configuration.environment,
            destination_gas,
        ) + DEPTH_TOLERANCE_METER
            < configuration.gas_thresholds.po2_min_bar
        && current_gas.max_operating_depth_meter > shallow_depth_meter + DEPTH_TOLERANCE_METER
        && current_gas.max_operating_depth_meter < deep_depth_meter - DEPTH_TOLERANCE_METER
    {
        split_depths.push(current_gas.max_operating_depth_meter);
    }

    split_depths.sort_by(f64::total_cmp);
    if end_depth_meter < start_depth_meter {
        split_depths.reverse();
    }

    let mut waypoints = Vec::with_capacity(split_depths.len() + 2);
    waypoints.push(start_depth_meter);
    for depth in split_depths {
        if waypoints
            .last()
            .is_none_or(|last| (*last - depth).abs() > DEPTH_TOLERANCE_METER)
        {
            waypoints.push(depth);
        }
    }
    if waypoints
        .last()
        .is_none_or(|last| (*last - end_depth_meter).abs() > DEPTH_TOLERANCE_METER)
    {
        waypoints.push(end_depth_meter);
    }

    let mut legs: Vec<ProfileTransitionLeg<'a>> =
        Vec::with_capacity(waypoints.len().saturating_sub(1));
    for interval in waypoints.windows(2) {
        let leg_start = interval[0];
        let leg_end = interval[1];
        let leg_shallow = leg_start.min(leg_end);
        let leg_deep = leg_start.max(leg_end);
        let travel_candidate = select_travel_gas_for_span(configuration, leg_shallow, leg_deep);
        let leg_gas = if let Some(travel_gas) = travel_candidate {
            travel_gas
        } else if (leg_end < leg_start
            && leg_deep > destination_gas.max_operating_depth_meter + DEPTH_TOLERANCE_METER)
            || (leg_end > leg_start
                && gas_po2_at_depth_bar(leg_shallow, &configuration.environment, destination_gas)
                    + DEPTH_TOLERANCE_METER
                    < configuration.gas_thresholds.po2_min_bar
                && leg_deep <= current_gas.max_operating_depth_meter + DEPTH_TOLERANCE_METER
                && gas_po2_at_depth_bar(leg_shallow, &configuration.environment, current_gas)
                    + DEPTH_TOLERANCE_METER
                    >= configuration.gas_thresholds.po2_min_bar)
        {
            current_gas
        } else {
            destination_gas
        };

        if let Some(previous) = legs.last_mut() {
            if previous.gas.id == leg_gas.id {
                previous.end_depth_meter = leg_end;
                continue;
            }
        }

        legs.push(ProfileTransitionLeg {
            start_depth_meter: leg_start,
            end_depth_meter: leg_end,
            gas: leg_gas,
        });
    }

    legs
}

fn select_travel_gas_for_span(
    configuration: &GlobalSettings,
    min_transition_depth_meter: f64,
    max_transition_depth_meter: f64,
) -> Option<&GasRackEntry> {
    let mut selected_travel_gas: Option<&GasRackEntry> = None;

    for gas in &configuration.gas_rack {
        if !matches!(gas.usage_type, GasUsageType::Travel) {
            continue;
        }

        if max_transition_depth_meter > gas.switch_depth_meter + DEPTH_TOLERANCE_METER
            || max_transition_depth_meter > gas.max_operating_depth_meter + DEPTH_TOLERANCE_METER
        {
            continue;
        }

        if gas_po2_at_depth_bar(min_transition_depth_meter, &configuration.environment, gas)
            + DEPTH_TOLERANCE_METER
            < configuration.gas_thresholds.po2_min_bar
        {
            continue;
        }

        if match selected_travel_gas {
            Some(selected) => is_preferred_profile_transition_gas(gas, selected),
            None => true,
        } {
            selected_travel_gas = Some(gas);
        }
    }

    selected_travel_gas
}

pub(crate) fn active_profile_transition_gas<'a>(
    configuration: &'a GlobalSettings,
    start_depth_meter: f64,
    end_depth_meter: f64,
    destination_gas: &'a GasRackEntry,
) -> &'a GasRackEntry {
    if matches!(configuration.rebreather_setup.mode, RebreatherMode::Ccr) {
        return destination_gas;
    }

    let min_transition_depth_meter = start_depth_meter.min(end_depth_meter);
    let max_transition_depth_meter = start_depth_meter.max(end_depth_meter);

    select_travel_gas_for_span(
        configuration,
        min_transition_depth_meter,
        max_transition_depth_meter,
    )
    .unwrap_or(destination_gas)
}

fn apply_constant_depth_event(
    configuration: &GlobalSettings,
    tissues: TissueState,
    depth_meter: f64,
    duration_min: f64,
    gas_id: &str,
) -> Option<TissueState> {
    let gas = selected_gas(configuration, gas_id)?;
    let inspired = modeled_inspired_inert_gas_pressures(configuration, gas, depth_meter);

    Some(update_constant_depth(tissues, inspired, duration_min))
}

fn event_exposure_gas_id(event: &RuntimeEvent) -> &str {
    match event {
        RuntimeEvent::Descent { gas_id, .. }
        | RuntimeEvent::ProfileTransition { gas_id, .. }
        | RuntimeEvent::ConstantDepthSegment { gas_id, .. }
        | RuntimeEvent::Ascent { gas_id, .. }
        | RuntimeEvent::GasSwitchDelay { gas_id, .. }
        | RuntimeEvent::DecoStopHold { gas_id, .. } => gas_id,
        RuntimeEvent::GasSwitch { to_gas_id, .. } => to_gas_id,
    }
}

fn event_exposure_depth_meter(event: &RuntimeEvent) -> f64 {
    match event {
        RuntimeEvent::Descent {
            start_depth_meter,
            end_depth_meter,
            ..
        }
        | RuntimeEvent::ProfileTransition {
            start_depth_meter,
            end_depth_meter,
            ..
        }
        | RuntimeEvent::Ascent {
            start_depth_meter,
            end_depth_meter,
            ..
        } => start_depth_meter.max(*end_depth_meter),
        RuntimeEvent::ConstantDepthSegment { depth_meter, .. }
        | RuntimeEvent::GasSwitch { depth_meter, .. }
        | RuntimeEvent::GasSwitchDelay { depth_meter, .. }
        | RuntimeEvent::DecoStopHold { depth_meter, .. } => *depth_meter,
    }
    .max(0.0)
}

fn event_depth_endpoints(event: &RuntimeEvent) -> (f64, f64) {
    match event {
        RuntimeEvent::Descent {
            start_depth_meter,
            end_depth_meter,
            ..
        }
        | RuntimeEvent::ProfileTransition {
            start_depth_meter,
            end_depth_meter,
            ..
        }
        | RuntimeEvent::Ascent {
            start_depth_meter,
            end_depth_meter,
            ..
        } => (*start_depth_meter, *end_depth_meter),
        RuntimeEvent::ConstantDepthSegment { depth_meter, .. }
        | RuntimeEvent::GasSwitch { depth_meter, .. }
        | RuntimeEvent::GasSwitchDelay { depth_meter, .. }
        | RuntimeEvent::DecoStopHold { depth_meter, .. } => (*depth_meter, *depth_meter),
    }
}

fn event_exposure_duration_min(event: &RuntimeEvent) -> Option<f64> {
    match event {
        RuntimeEvent::GasSwitch { .. } => None,
        _ => Some(event_duration_min(event)),
    }
}

fn profile_transition_event(
    start_depth_meter: f64,
    end_depth_meter: f64,
    duration_min: f64,
    gas_id: &str,
) -> RuntimeEvent {
    if start_depth_meter <= DEPTH_TOLERANCE_METER && end_depth_meter > start_depth_meter {
        return RuntimeEvent::Descent {
            start_depth_meter,
            end_depth_meter,
            duration_min,
            gas_id: gas_id.to_string(),
        };
    }

    RuntimeEvent::ProfileTransition {
        start_depth_meter,
        end_depth_meter,
        duration_min,
        gas_id: gas_id.to_string(),
    }
}

fn profile_transition_duration_min(
    start_depth_meter: f64,
    end_depth_meter: f64,
    configuration: &GlobalSettings,
) -> f64 {
    let depth_delta_meter = (end_depth_meter - start_depth_meter).abs();
    let rate_meter_per_min = if end_depth_meter >= start_depth_meter {
        configuration.rates.descent_meter_per_min
    } else {
        configuration
            .rates
            .ascent_profile
            .bottom_to_first_stop_meter_per_min
    };

    segment_duration_min(depth_delta_meter, rate_meter_per_min)
}

fn is_preferred_profile_transition_gas(candidate: &GasRackEntry, selected: &GasRackEntry) -> bool {
    candidate.f_o2 > selected.f_o2 + f64::EPSILON
        || ((candidate.f_o2 - selected.f_o2).abs() <= f64::EPSILON
            && candidate.switch_depth_meter > selected.switch_depth_meter)
}

#[cfg(test)]
mod tests {
    use super::super::settings::*;
    use super::super::test_support::default_configuration;
    use super::*;

    #[test]
    fn serializes_runtime_events_with_camel_case_fields() {
        let event = RuntimeEvent::Descent {
            start_depth_meter: 0.0,
            end_depth_meter: 30.0,
            duration_min: 1.5,
            gas_id: "cyl_default_01".to_string(),
        };

        let value = serde_json::to_value(event).expect("event should serialize");

        assert_eq!(value["kind"], "descent");
        assert_eq!(value["startDepthMeter"], 0.0);
        assert_eq!(value["endDepthMeter"], 30.0);
        assert_eq!(value["durationMin"], 1.5);
        assert_eq!(value["gasId"], "cyl_default_01");
    }

    #[test]
    fn first_descent_is_included_in_configured_bottom_time() {
        let configuration = default_configuration();
        let profile_runtime = build_profile_runtime(
            &configuration,
            &[RuntimeProfileSegment {
                target_depth_meter: 45.0,
                duration_min: 30.0,
                gas_id: "cyl_default_01".to_string(),
            }],
        )
        .expect("profile runtime should build");

        assert!(matches!(
            &profile_runtime.events[0],
            RuntimeEvent::Descent { duration_min, .. }
                if (*duration_min - 2.5).abs() <= f64::EPSILON
        ));
        assert!(matches!(
            &profile_runtime.events[1],
            RuntimeEvent::ConstantDepthSegment { duration_min, .. }
                if (*duration_min - 27.5).abs() <= f64::EPSILON
        ));
    }

    #[test]
    fn bottom_time_excludes_descent_when_disabled() {
        let mut configuration = default_configuration();
        configuration.rates.include_descent_in_bottom_time = false;
        let profile_runtime = build_profile_runtime(
            &configuration,
            &[RuntimeProfileSegment {
                target_depth_meter: 45.0,
                duration_min: 30.0,
                gas_id: "cyl_default_01".to_string(),
            }],
        )
        .expect("profile runtime should build");

        assert!(matches!(
            &profile_runtime.events[0],
            RuntimeEvent::Descent { duration_min, .. }
                if (*duration_min - 2.5).abs() <= f64::EPSILON
        ));
        assert!(matches!(
            &profile_runtime.events[1],
            RuntimeEvent::ConstantDepthSegment { duration_min, .. }
                if (*duration_min - 30.0).abs() <= f64::EPSILON
        ));
    }

    #[test]
    fn shallower_profile_transition_holds_until_target_depth_is_tolerated() {
        let configuration = default_configuration();
        let gas =
            selected_gas(&configuration, "cyl_default_01").expect("air gas should be present");
        let surface_inspired = inspired_inert_gas_pressures(0.0, &configuration.environment, gas);
        let mut loaded_tissues = surface_equilibrium(surface_inspired);
        loaded_tissues.compartments[5].nitrogen_bar = 4.0;
        let mut events = Vec::new();
        let transition_step = ProfileTransitionStep {
            current_depth_meter: 30.0,
            target_depth_meter: 18.0,
            travel_duration_min: 1.2,
            transition_gas: gas,
            use_descent_event: false,
        };
        let tissues_after_transition = add_profile_transition_runtime(
            &configuration,
            loaded_tissues,
            &transition_step,
            &mut events,
        )
        .expect("profile transition should be admitted after hold time");

        assert!(events.windows(2).any(|events| matches!(
            (&events[0], &events[1]),
            (
                RuntimeEvent::DecoStopHold {
                    depth_meter: 30.0,
                    gas_id,
                    ..
                },
                RuntimeEvent::ProfileTransition {
                    start_depth_meter: 30.0,
                    end_depth_meter: 18.0,
                    gas_id: transition_gas_id,
                    ..
                }
            ) if gas_id == "cyl_default_01" && transition_gas_id == "cyl_default_01"
        )));
        assert!(tissues_allow_depth(
            &tissues_after_transition,
            18.0,
            configuration.conservatism.gf_high,
            &configuration.environment,
        ));
    }

    #[test]
    fn ccr_profile_transition_does_not_auto_pick_travel_gas() {
        let mut configuration = default_configuration();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        configuration.gas_rack.push(GasRackEntry {
            id: "ean32_travel".to_string(),
            name: "EAN32 Travel".to_string(),
            f_o2: 0.32,
            f_he: 0.0,
            f_n2: 0.68,
            usage_type: GasUsageType::Travel,
            switch_depth_meter: 30.0,
            max_operating_depth_meter: 30.0,
            is_diluent: false,
            is_bailout: false,
            tank_volume_liter: None,
            start_pressure_bar: None,
        });
        let destination_gas = selected_gas(&configuration, "cyl_default_01")
            .expect("destination gas should be present");

        let transition_gas =
            active_profile_transition_gas(&configuration, 0.0, 30.0, destination_gas);

        assert_eq!(transition_gas.id, "cyl_default_01");
    }

    #[test]
    fn ccr_runtime_exposures_use_setpoint_pressure() {
        let mut configuration = default_configuration();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        configuration
            .rebreather_setup
            .ccr_options
            .default_setpoint_bar = 1.2;
        let events = vec![RuntimeEvent::ConstantDepthSegment {
            depth_meter: 30.0,
            duration_min: 10.0,
            gas_id: "cyl_default_01".to_string(),
        }];

        let exposures =
            build_runtime_exposures(&configuration, &events).expect("exposures should build");

        assert_eq!(exposures.len(), 1);
        assert_eq!(exposures[0].mode, RebreatherMode::Ccr);
        assert_eq!(exposures[0].setpoint_bar, Some(1.2));
        assert_eq!(exposures[0].configured_setpoint_bar, Some(1.2));
        assert!(!exposures[0].shallow_diluent_fallback_active);
        assert!(!exposures[0].hyperoxic_diluent_intercepted);
        assert_eq!(exposures[0].oxygen_bar, 1.2);
        assert_eq!(
            exposures[0].diluent_gas_id.as_deref(),
            Some("cyl_default_01")
        );
        assert!(exposures[0].nitrogen_bar < 4.0463 * 0.79);
    }

    #[test]
    fn ccr_runtime_exposures_report_the_hyperoxic_diluent_floor() {
        let mut configuration = default_configuration();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        let events = vec![RuntimeEvent::ConstantDepthSegment {
            depth_meter: 45.0,
            duration_min: 10.0,
            gas_id: "cyl_default_01".to_string(),
        }];

        let exposures =
            build_runtime_exposures(&configuration, &events).expect("exposures should build");
        let exposure = &exposures[0];
        let expected_diluent_oxygen_bar = exposure.ambient_pressure_bar * 0.21;

        assert_eq!(exposure.configured_setpoint_bar, Some(1.1));
        assert_eq!(
            exposure.diluent_oxygen_bar,
            Some(expected_diluent_oxygen_bar)
        );
        assert_eq!(exposure.setpoint_bar, Some(expected_diluent_oxygen_bar));
        assert_eq!(exposure.oxygen_bar, expected_diluent_oxygen_bar);
        assert!(!exposure.shallow_diluent_fallback_active);
        assert!(exposure.hyperoxic_diluent_intercepted);
        assert_eq!(exposure.setpoint_profile.len(), 2);
        assert_eq!(
            exposure.setpoint_profile[0].oxygen_bar,
            expected_diluent_oxygen_bar
        );
        assert_eq!(exposure.setpoint_profile[1].elapsed_time_min, 10.0);
    }

    #[test]
    fn ccr_moving_exposure_profiles_the_exact_diluent_floor_crossover() {
        let mut configuration = default_configuration();
        configuration.rebreather_setup.mode = RebreatherMode::Ccr;
        let events = vec![RuntimeEvent::Descent {
            start_depth_meter: 0.0,
            end_depth_meter: 45.0,
            duration_min: 2.5,
            gas_id: "cyl_default_01".to_string(),
        }];

        let exposures =
            build_runtime_exposures(&configuration, &events).expect("exposures should build");
        let points = &exposures[0].setpoint_profile;

        assert_eq!(points.len(), 5);
        assert_eq!(points[0].elapsed_time_min, 0.0);
        assert_eq!(points[0].depth_meter, 0.0);
        assert!(points[0].oxygen_bar < 1.1);
        assert!(points[0].shallow_diluent_fallback_active);
        assert_eq!(points[1].elapsed_time_min, points[2].elapsed_time_min);
        assert_eq!(points[1].depth_meter, points[2].depth_meter);
        assert!(points[1].oxygen_bar < 1.1);
        assert!(points[1].shallow_diluent_fallback_active);
        assert!((points[2].oxygen_bar - 1.1).abs() < 1e-9);
        assert!(!points[2].shallow_diluent_fallback_active);
        assert!(points[3].elapsed_time_min > 0.0 && points[3].elapsed_time_min < 2.5);
        assert!((points[3].oxygen_bar - 1.1).abs() < 1e-9);
        assert_eq!(points[4].elapsed_time_min, 2.5);
        assert_eq!(points[4].depth_meter, 45.0);
        assert!(points[4].oxygen_bar > 1.1);
        assert!(points[4].hyperoxic_diluent_intercepted);
        assert!(exposures[0].shallow_diluent_fallback_active);
        assert!(exposures[0].hyperoxic_diluent_intercepted);
    }
}
