use super::super::algorithm::buhlmann;
use super::super::planner::{
    calculate_plan, DivePlanRequest, DivePlanResult, DiveProfileSegmentInput,
    SquareDiveProfileInput,
};
use super::super::runtime::{RuntimeEvent, RuntimeEventKind};
use super::super::settings::RebreatherMode;
use super::super::test_support::{
    assert_close as assert_close_with_tolerance, default_configuration, ean32_travel_gas,
    ean50_bailout_gas, ean50_deco_gas, oxygen_bailout_gas, oxygen_deco_gas,
    trimix_10_50_bottom_gas, trimix_18_45_bailout_gas, trimix_18_45_bottom_gas,
    trimix_21_35_travel_gas,
};

const EPSILON: f64 = 1e-9;

fn square_request(depth_meter: f64, bottom_time_min: f64) -> DivePlanRequest {
    let mut configuration = default_configuration();
    configuration.rates.include_descent_in_bottom_time = false;
    configuration.rates.descent_meter_per_min = 20.0;

    DivePlanRequest {
        configuration,
        dive_profile: SquareDiveProfileInput {
            target_depth_meter: depth_meter,
            bottom_time_min,
            gas_id: "cyl_default_01".to_string(),
            segments: None,
        },
    }
}

fn mixed_gas_request() -> DivePlanRequest {
    let mut request = square_request(30.0, 20.0);
    request.configuration.gas_rack.push(ean50_deco_gas());
    request.configuration.gas_rack.push(ean32_travel_gas());
    request.dive_profile.segments = Some(vec![
        DiveProfileSegmentInput {
            target_depth_meter: 30.0,
            duration_min: 10.0,
            gas_id: "cyl_default_01".to_string(),
        },
        DiveProfileSegmentInput {
            target_depth_meter: 18.0,
            duration_min: 20.0,
            gas_id: "cyl_default_01".to_string(),
        },
    ]);

    request
}

fn fixed_setpoint_ccr_request() -> DivePlanRequest {
    let mut request = square_request(45.0, 30.0);
    request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
    request
        .configuration
        .rebreather_setup
        .ccr_options
        .default_setpoint_bar = 1.1;

    request
}

fn calculate_fixture(request: DivePlanRequest) -> DivePlanResult {
    calculate_plan(request).expect("fixture should calculate")
}

fn assert_close(actual: f64, expected: f64) {
    assert_close_with_tolerance(actual, expected, EPSILON);
}

fn event_kinds(result: &DivePlanResult) -> Vec<RuntimeEventKind> {
    result
        .runtime_timeline
        .iter()
        .map(RuntimeEvent::kind)
        .collect()
}

fn assert_metric_contract(result: &DivePlanResult) {
    assert_eq!(result.status, "estimate");
    assert_eq!(result.algorithm, "Buhlmann ZH-L16C");
    assert_eq!(result.compartment_count, buhlmann::COMPARTMENT_COUNT);
    assert_eq!(result.metric_base_units.depth, "meters");
    assert_eq!(result.metric_base_units.pressure, "bar");
    assert_eq!(result.metric_base_units.volume, "liters");
    assert_eq!(result.metric_base_units.temperature, "celsius");
    assert_eq!(result.metric_base_units.time, "minutes");
}

fn assert_timeline_snapshot_alignment(result: &DivePlanResult) {
    assert_eq!(
        result.tissue_snapshots.len(),
        result.runtime_timeline.len() + 1
    );
    assert!(result
        .tissue_snapshots
        .iter()
        .all(|snapshot| snapshot.compartments.len() == buhlmann::COMPARTMENT_COUNT));
}

struct SnapshotExpectation {
    index: usize,
    runtime_min: f64,
    depth_meter: f64,
    event_index: Option<usize>,
    event_kind: Option<RuntimeEventKind>,
    leading_compartment_number: usize,
    ceiling_depth_meter: f64,
    tolerated_ambient_pressure_bar: f64,
}

fn assert_snapshot_summary(result: &DivePlanResult, expected: SnapshotExpectation) {
    let snapshot = &result.tissue_snapshots[expected.index];

    assert_close(snapshot.runtime_min, expected.runtime_min);
    assert_close(snapshot.depth_meter, expected.depth_meter);
    assert_eq!(snapshot.event_index, expected.event_index);
    assert_eq!(snapshot.event_kind, expected.event_kind);
    assert_eq!(
        snapshot.leading_compartment_number,
        expected.leading_compartment_number
    );
    assert_close(snapshot.ceiling_depth_meter, expected.ceiling_depth_meter);
    assert_close(
        snapshot.tolerated_ambient_pressure_bar,
        expected.tolerated_ambient_pressure_bar,
    );
}

fn assert_ascent_event(
    event: &RuntimeEvent,
    start_depth_meter: f64,
    end_depth_meter: f64,
    duration_min: f64,
    gas_id: &str,
) {
    match event {
        RuntimeEvent::Ascent {
            start_depth_meter: actual_start,
            end_depth_meter: actual_end,
            duration_min: actual_duration,
            gas_id: actual_gas,
        } => {
            assert_close(*actual_start, start_depth_meter);
            assert_close(*actual_end, end_depth_meter);
            assert_close(*actual_duration, duration_min);
            assert_eq!(actual_gas, gas_id);
        }
        other => panic!("expected ascent event, got {other:?}"),
    }
}

#[test]
fn air_no_decompression_fixture_matches_current_baseline() {
    let result = calculate_fixture(square_request(18.0, 10.0));

    assert_metric_contract(&result);
    assert_eq!(result.no_decompression_limit_min, Some(28.0));
    assert!(!result.ascent_schedule.requires_decompression);
    assert!(result.ascent_schedule.decompression_stops.is_empty());
    assert!(result.ascent_schedule.gas_switches.is_empty());
    assert_eq!(result.ascent_schedule.total_decompression_stop_time_min, 0);
    assert_eq!(result.ascent_schedule.total_gas_switch_delay_time_min, 0);
    assert_close(result.ascent_schedule.total_ascent_time_min, 1.8);
    assert_close(result.ascent_schedule.final_depth_meter, 0.0);
    assert_eq!(
        event_kinds(&result),
        vec![
            RuntimeEventKind::Descent,
            RuntimeEventKind::ConstantDepthSegment,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
        ]
    );
    assert_ascent_event(&result.runtime_timeline[7], 3.0, 0.0, 0.3, "cyl_default_01");
    assert_timeline_snapshot_alignment(&result);
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 0,
            runtime_min: 0.0,
            depth_meter: 0.0,
            event_index: None,
            event_kind: None,
            leading_compartment_number: 16,
            ceiling_depth_meter: 0.0,
            tolerated_ambient_pressure_bar: 0.5780416446204995,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 2,
            runtime_min: 10.9,
            depth_meter: 18.0,
            event_index: Some(1),
            event_kind: Some(RuntimeEventKind::ConstantDepthSegment),
            leading_compartment_number: 2,
            ceiling_depth_meter: 0.0,
            tolerated_ambient_pressure_bar: 0.6748986848324957,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 8,
            runtime_min: 12.700000000000005,
            depth_meter: 0.0,
            event_index: Some(7),
            event_kind: Some(RuntimeEventKind::Ascent),
            leading_compartment_number: 2,
            ceiling_depth_meter: 0.0,
            tolerated_ambient_pressure_bar: 0.6582015301867183,
        },
    );
    assert_eq!(
        result.warnings,
        vec!["Planner includes v0 runtime timeline and tissue snapshots for review.".to_string(),]
    );
}

#[test]
fn air_decompression_stop_fixture_matches_current_baseline() {
    let result = calculate_fixture(square_request(30.0, 20.0));

    assert_metric_contract(&result);
    assert_eq!(result.no_decompression_limit_min, Some(8.0));
    assert!(result.ascent_schedule.requires_decompression);
    assert_eq!(result.ascent_schedule.decompression_stops.len(), 1);
    assert_close(
        result.ascent_schedule.decompression_stops[0].depth_meter,
        6.0,
    );
    assert_eq!(
        result.ascent_schedule.decompression_stops[0].duration_min,
        6
    );
    assert_eq!(
        result.ascent_schedule.decompression_stops[0].gas_id,
        "cyl_default_01"
    );
    assert!(result.ascent_schedule.gas_switches.is_empty());
    assert_eq!(result.ascent_schedule.total_decompression_stop_time_min, 6);
    assert_eq!(result.ascent_schedule.total_gas_switch_delay_time_min, 0);
    assert_close(result.ascent_schedule.total_ascent_time_min, 15.8);
    assert_eq!(
        event_kinds(&result),
        vec![
            RuntimeEventKind::Descent,
            RuntimeEventKind::ConstantDepthSegment,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::DecoStopHold,
            RuntimeEventKind::Ascent,
        ]
    );
    assert_ascent_event(
        &result.runtime_timeline[2],
        30.0,
        12.0,
        1.8,
        "cyl_default_01",
    );
    assert_ascent_event(&result.runtime_timeline[6], 6.0, 0.0, 6.0, "cyl_default_01");
    assert_timeline_snapshot_alignment(&result);
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 2,
            runtime_min: 21.5,
            depth_meter: 30.0,
            event_index: Some(1),
            event_kind: Some(RuntimeEventKind::ConstantDepthSegment),
            leading_compartment_number: 2,
            ceiling_depth_meter: 4.940043681696555,
            tolerated_ambient_pressure_bar: 1.5218244992147452,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 6,
            runtime_min: 31.3,
            depth_meter: 6.0,
            event_index: Some(5),
            event_kind: Some(RuntimeEventKind::DecoStopHold),
            leading_compartment_number: 4,
            ceiling_depth_meter: 1.2375553167108497,
            tolerated_ambient_pressure_bar: 1.1404681976212174,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 7,
            runtime_min: 37.3,
            depth_meter: 0.0,
            event_index: Some(6),
            event_kind: Some(RuntimeEventKind::Ascent),
            leading_compartment_number: 5,
            ceiling_depth_meter: 0.0,
            tolerated_ambient_pressure_bar: 1.0053503575238676,
        },
    );
    assert_eq!(
        result.warnings,
        vec![
            "Planner includes v0 runtime timeline and tissue snapshots for review.".to_string(),
            "Decompression stop schedule is a deterministic v0 estimate.".to_string(),
        ]
    );
}

#[test]
fn mixed_travel_and_deco_fixture_matches_current_baseline() {
    let result = calculate_fixture(mixed_gas_request());

    assert_metric_contract(&result);
    assert_eq!(result.no_decompression_limit_min, Some(0.0));
    assert!(result.ascent_schedule.requires_decompression);
    assert!(result.ascent_schedule.decompression_stops.is_empty());
    assert_eq!(result.ascent_schedule.gas_switches.len(), 1);
    assert_close(result.ascent_schedule.gas_switches[0].depth_meter, 9.0);
    assert_eq!(
        result.ascent_schedule.gas_switches[0].from_gas_id,
        "cyl_default_01"
    );
    assert_eq!(
        result.ascent_schedule.gas_switches[0].to_gas_id,
        "ean50_deco"
    );
    assert_eq!(result.ascent_schedule.gas_switches[0].delay_min, 1);
    assert_eq!(result.ascent_schedule.total_decompression_stop_time_min, 0);
    assert_eq!(result.ascent_schedule.total_gas_switch_delay_time_min, 1);
    assert_close(result.ascent_schedule.total_ascent_time_min, 8.9);
    assert_eq!(
        event_kinds(&result),
        vec![
            RuntimeEventKind::GasSwitch,
            RuntimeEventKind::Descent,
            RuntimeEventKind::GasSwitch,
            RuntimeEventKind::ConstantDepthSegment,
            RuntimeEventKind::GasSwitch,
            RuntimeEventKind::ProfileTransition,
            RuntimeEventKind::GasSwitch,
            RuntimeEventKind::ConstantDepthSegment,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::GasSwitch,
            RuntimeEventKind::GasSwitchDelay,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
        ]
    );

    match &result.runtime_timeline[0] {
        RuntimeEvent::GasSwitch {
            depth_meter,
            from_gas_id,
            to_gas_id,
        } => {
            assert_close(*depth_meter, 0.0);
            assert_eq!(from_gas_id, "cyl_default_01");
            assert_eq!(to_gas_id, "ean32_travel");
        }
        other => panic!("expected initial travel gas switch, got {other:?}"),
    }
    match &result.runtime_timeline[5] {
        RuntimeEvent::ProfileTransition {
            start_depth_meter,
            end_depth_meter,
            duration_min,
            gas_id,
        } => {
            assert_close(*start_depth_meter, 30.0);
            assert_close(*end_depth_meter, 18.0);
            assert_close(*duration_min, 1.2);
            assert_eq!(gas_id, "ean32_travel");
        }
        other => panic!("expected travel profile transition, got {other:?}"),
    }
    match &result.runtime_timeline[10] {
        RuntimeEvent::GasSwitchDelay {
            depth_meter,
            duration_min,
            gas_id,
        } => {
            assert_close(*depth_meter, 9.0);
            assert_eq!(*duration_min, 1);
            assert_eq!(gas_id, "ean50_deco");
        }
        other => panic!("expected deco gas switch delay, got {other:?}"),
    }
    assert_ascent_event(&result.runtime_timeline[12], 6.0, 0.0, 6.0, "ean50_deco");
    assert_timeline_snapshot_alignment(&result);
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 4,
            runtime_min: 11.5,
            depth_meter: 30.0,
            event_index: Some(3),
            event_kind: Some(RuntimeEventKind::ConstantDepthSegment),
            leading_compartment_number: 1,
            ceiling_depth_meter: 1.2388435291280695,
            tolerated_ambient_pressure_bar: 1.140600883500191,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 8,
            runtime_min: 32.7,
            depth_meter: 18.0,
            event_index: Some(7),
            event_kind: Some(RuntimeEventKind::ConstantDepthSegment),
            leading_compartment_number: 3,
            ceiling_depth_meter: 1.6491499873887319,
            tolerated_ambient_pressure_bar: 1.1828624487010393,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 11,
            runtime_min: 34.6,
            depth_meter: 9.0,
            event_index: Some(10),
            event_kind: Some(RuntimeEventKind::GasSwitchDelay),
            leading_compartment_number: 4,
            ceiling_depth_meter: 1.1683094244246972,
            tolerated_ambient_pressure_bar: 1.1333358707157437,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 13,
            runtime_min: 41.6,
            depth_meter: 0.0,
            event_index: Some(12),
            event_kind: Some(RuntimeEventKind::Ascent),
            leading_compartment_number: 5,
            ceiling_depth_meter: 0.0,
            tolerated_ambient_pressure_bar: 0.9375488442360096,
        },
    );
    assert_eq!(
        result.warnings,
        vec![
            "Planner includes v0 runtime timeline and tissue snapshots for review."
                .to_string(),
            "Multi-segment no-decompression limit is estimated as remaining time at the final segment depth."
                .to_string(),
            "Deco gas switches use configured switch depths and delay timing in the v0 ascent schedule."
                .to_string(),
            "Travel gases are represented as eligible profile transition runtime events in v0."
                .to_string(),
            "Decompression stop schedule is a deterministic v0 estimate.".to_string(),
        ]
    );
}

#[test]
fn fixed_setpoint_ccr_fixture_matches_current_baseline() {
    let result = calculate_fixture(fixed_setpoint_ccr_request());

    assert_metric_contract(&result);
    assert_eq!(result.no_decompression_limit_min, Some(4.0));
    assert!(result.ascent_schedule.requires_decompression);
    assert_eq!(
        result
            .ascent_schedule
            .decompression_stops
            .iter()
            .map(|stop| (stop.depth_meter, stop.duration_min, stop.gas_id.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (18.0, 1, "cyl_default_01"),
            (15.0, 2, "cyl_default_01"),
            (12.0, 3, "cyl_default_01"),
            (9.0, 5, "cyl_default_01"),
            (6.0, 21, "cyl_default_01"),
        ]
    );
    assert!(result.ascent_schedule.gas_switches.is_empty());
    assert_eq!(result.ascent_schedule.total_decompression_stop_time_min, 32);
    assert_eq!(result.ascent_schedule.total_gas_switch_delay_time_min, 0);
    assert_close(result.ascent_schedule.total_ascent_time_min, 46.1);
    assert_eq!(
        event_kinds(&result),
        vec![
            RuntimeEventKind::Descent,
            RuntimeEventKind::ConstantDepthSegment,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::DecoStopHold,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::DecoStopHold,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::DecoStopHold,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::DecoStopHold,
            RuntimeEventKind::Ascent,
            RuntimeEventKind::DecoStopHold,
            RuntimeEventKind::Ascent,
        ]
    );
    assert_ascent_event(
        &result.runtime_timeline[2],
        45.0,
        24.0,
        2.1,
        "cyl_default_01",
    );
    assert_ascent_event(
        &result.runtime_timeline[14],
        6.0,
        0.0,
        6.0,
        "cyl_default_01",
    );

    assert_eq!(
        result.runtime_exposures.len(),
        result.runtime_timeline.len()
    );
    assert!(result.runtime_exposures.iter().all(|exposure| {
        exposure.mode == RebreatherMode::Ccr
            && exposure.gas_id == "cyl_default_01"
            && exposure.diluent_gas_id.as_deref() == Some("cyl_default_01")
            && exposure.configured_setpoint_bar == Some(1.1)
    }));
    let descent = &result.runtime_exposures[0];
    assert!(descent.shallow_diluent_fallback_active);
    assert!(descent.hyperoxic_diluent_intercepted);
    assert!(descent
        .setpoint_profile
        .iter()
        .any(|point| point.shallow_diluent_fallback_active));
    assert!(descent
        .setpoint_profile
        .iter()
        .any(|point| point.hyperoxic_diluent_intercepted));

    let bottom = &result.runtime_exposures[1];
    assert_close(bottom.oxygen_bar, 1.1860799999999998);
    assert_close(bottom.nitrogen_bar, 4.40522);
    assert_close(bottom.helium_bar, 0.0);
    assert!(bottom.hyperoxic_diluent_intercepted);

    let first_stop = &result.runtime_exposures[5];
    assert_eq!(first_stop.event_kind, RuntimeEventKind::DecoStopHold);
    assert_close(first_stop.oxygen_bar, 1.1);
    assert_close(first_stop.nitrogen_bar, 1.7102999999999997);
    assert_close(first_stop.helium_bar, 0.0);

    let final_ascent = &result.runtime_exposures[14];
    assert!(final_ascent.shallow_diluent_fallback_active);
    assert_close(
        final_ascent
            .setpoint_profile
            .last()
            .expect("final setpoint point")
            .oxygen_bar,
        0.21272999999999997,
    );

    assert_timeline_snapshot_alignment(&result);
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 2,
            runtime_min: 32.25,
            depth_meter: 45.0,
            event_index: Some(1),
            event_kind: Some(RuntimeEventKind::ConstantDepthSegment),
            leading_compartment_number: 2,
            ceiling_depth_meter: 14.560905919582035,
            tolerated_ambient_pressure_bar: 2.5127733097169496,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 14,
            runtime_min: 72.35,
            depth_meter: 6.0,
            event_index: Some(13),
            event_kind: Some(RuntimeEventKind::DecoStopHold),
            leading_compartment_number: 7,
            ceiling_depth_meter: 0.6763974556274738,
            tolerated_ambient_pressure_bar: 1.0826689379296297,
        },
    );
    assert_snapshot_summary(
        &result,
        SnapshotExpectation {
            index: 15,
            runtime_min: 78.35,
            depth_meter: 0.0,
            event_index: Some(14),
            event_kind: Some(RuntimeEventKind::Ascent),
            leading_compartment_number: 7,
            ceiling_depth_meter: 0.0,
            tolerated_ambient_pressure_bar: 1.0032832404092809,
        },
    );
    assert!(result.bailout_plan.is_none());
    assert_eq!(
        result.warnings,
        vec![
            "Planner includes v0 runtime timeline and tissue snapshots for review.".to_string(),
            "Decompression stop schedule is a deterministic v0 estimate.".to_string(),
            "CCR shallow-water diluent fallback was active in 2 runtime events; Air used raw diluent pO2 0.213 bar at 0.0 m because ambient pressure was below the configured 1.100 bar setpoint."
                .to_string(),
            "CCR hyperoxic diluent interceptor was active in 3 runtime events; Air diluent raised modeled loop pO2 from 1.100 bar to 1.186 bar at 45.0 m."
                .to_string(),
            "CCR bailout track is not calculated because no bailout gases are designated."
                .to_string(),
        ]
    );
}

fn normoxic_trimix_60m_request() -> DivePlanRequest {
    let mut request = square_request(60.0, 25.0);
    request.configuration.gas_rack[0] = trimix_18_45_bottom_gas();
    request.dive_profile.gas_id = "cyl_tx18_45".to_string();
    request
        .configuration
        .gas_rack
        .extend([ean50_deco_gas(), oxygen_deco_gas()]);
    request
}

fn hypoxic_trimix_100m_request() -> DivePlanRequest {
    let mut request = square_request(100.0, 20.0);
    request.configuration.gas_rack[0] = trimix_10_50_bottom_gas();
    request.dive_profile.gas_id = "cyl_tx10_50".to_string();
    request.configuration.gas_rack.extend([
        trimix_21_35_travel_gas(),
        ean50_deco_gas(),
        oxygen_deco_gas(),
    ]);
    request
}

fn ccr_trimix_bailout_60m_request() -> DivePlanRequest {
    let mut request = square_request(60.0, 30.0);
    request.configuration.rebreather_setup.mode = RebreatherMode::Ccr;
    request
        .configuration
        .rebreather_setup
        .ccr_options
        .default_setpoint_bar = 1.3;
    request.configuration.gas_rack[0] = trimix_18_45_bottom_gas();
    request.dive_profile.gas_id = "cyl_tx18_45".to_string();
    request.configuration.gas_rack.extend([
        trimix_18_45_bailout_gas(),
        ean50_bailout_gas(),
        oxygen_bailout_gas(),
    ]);
    request
        .configuration
        .planner_setup
        .bailout_rmv_liter_per_min = Some(35.0);
    request
}

#[test]
fn normoxic_trimix_60m_fixture_matches_current_baseline() {
    let result = calculate_fixture(normoxic_trimix_60m_request());

    assert_metric_contract(&result);
    assert_timeline_snapshot_alignment(&result);
    assert!(result.ascent_schedule.requires_decompression);
    assert!(!result.ascent_schedule.decompression_stops.is_empty());
    assert_eq!(result.ascent_schedule.gas_switches.len(), 2);
    assert_eq!(
        result.ascent_schedule.gas_switches[0].to_gas_id,
        "ean50_deco"
    );
    assert_eq!(result.ascent_schedule.gas_switches[0].depth_meter, 21.0);
    assert_eq!(
        result.ascent_schedule.gas_switches[1].to_gas_id,
        "oxygen_deco"
    );
    assert_eq!(result.ascent_schedule.gas_switches[1].depth_meter, 6.0);

    let first_stop = result.ascent_schedule.decompression_stops.first().unwrap();
    assert!(first_stop.depth_meter >= 24.0);

    let bottom = &result.runtime_exposures[1];
    assert_eq!(bottom.gas_id, "cyl_tx18_45");
    assert_close(bottom.oxygen_bar, 1.29474);
    assert_close(bottom.nitrogen_bar, 2.640431);
    assert_close(bottom.helium_bar, 3.211335);

    let o2_stop = result
        .runtime_exposures
        .iter()
        .find(|e| e.gas_id == "oxygen_deco" && e.event_kind == RuntimeEventKind::DecoStopHold)
        .expect("O2 stop hold");
    assert_close(o2_stop.oxygen_bar, 1.631);
    assert_close(o2_stop.nitrogen_bar, 0.0);
    assert_close(o2_stop.helium_bar, 0.0);
}

#[test]
fn hypoxic_trimix_100m_fixture_matches_current_baseline() {
    let result = calculate_fixture(hypoxic_trimix_100m_request());

    assert_metric_contract(&result);
    assert_timeline_snapshot_alignment(&result);
    assert!(result.ascent_schedule.requires_decompression);

    // Verify initial surface gas switch to travel gas to prevent hypoxia:
    let initial_switch = &result.runtime_timeline[0];
    assert!(matches!(
        initial_switch,
        RuntimeEvent::GasSwitch {
            depth_meter: 0.0,
            ref from_gas_id,
            ref to_gas_id,
        } if from_gas_id == "cyl_tx10_50" && to_gas_id == "tx21_35_travel"
    ));

    // Verify auto-applied travel gas on descent:
    let descent_travel = &result.runtime_timeline[1];
    assert!(matches!(
        descent_travel,
        RuntimeEvent::Descent {
            start_depth_meter: 0.0,
            end_depth_meter: 40.0,
            ref gas_id,
            ..
        } if gas_id == "tx21_35_travel"
    ));

    // Verify descent switch from travel gas to bottom gas:
    let descent_switch = &result.runtime_timeline[2];
    assert!(matches!(
        descent_switch,
        RuntimeEvent::GasSwitch {
            depth_meter: 40.0,
            ref from_gas_id,
            ref to_gas_id,
        } if from_gas_id == "tx21_35_travel" && to_gas_id == "cyl_tx10_50"
    ));

    // Verify deep descent leg on bottom gas:
    let descent_bottom = &result.runtime_timeline[3];
    assert!(matches!(
        descent_bottom,
        RuntimeEvent::Descent {
            start_depth_meter: 40.0,
            end_depth_meter: 100.0,
            ref gas_id,
            ..
        } if gas_id == "cyl_tx10_50"
    ));

    // Verify ascent switches include travel gas, EAN50, and O2:
    assert!(result
        .ascent_schedule
        .gas_switches
        .iter()
        .any(|s| s.to_gas_id == "tx21_35_travel"));
    assert!(result
        .ascent_schedule
        .gas_switches
        .iter()
        .any(|s| s.to_gas_id == "ean50_deco" && s.depth_meter == 21.0));
    assert!(result
        .ascent_schedule
        .gas_switches
        .iter()
        .any(|s| s.to_gas_id == "oxygen_deco" && s.depth_meter == 6.0));
}

#[test]
fn ccr_trimix_bailout_60m_fixture_matches_current_baseline() {
    let result = calculate_fixture(ccr_trimix_bailout_60m_request());

    assert_metric_contract(&result);
    assert_timeline_snapshot_alignment(&result);

    // Verify primary CCR track:
    assert_eq!(result.algorithm, "Buhlmann ZH-L16C");
    assert!(result
        .runtime_exposures
        .iter()
        .all(|e| e.mode == RebreatherMode::Ccr));

    // Verify parallel bailout track:
    let bailout = result.bailout_plan.as_ref().expect("bailout plan exists");
    assert_eq!(bailout.trigger_depth_meter, 60.0);
    assert_eq!(bailout.trigger_runtime_min, 33.0);
    assert_eq!(bailout.trigger_diluent_gas_id, "cyl_tx18_45");
    assert_eq!(bailout.initial_bailout_gas_id, "bailout_tx18_45");
    assert!(bailout.ascent_schedule.requires_decompression);
    assert!(bailout
        .ascent_schedule
        .gas_switches
        .iter()
        .any(|s| s.to_gas_id == "bailout_ean50"));
    assert!(bailout
        .ascent_schedule
        .gas_switches
        .iter()
        .any(|s| s.to_gas_id == "bailout_oxygen"));

    // Verify bailout gas volume plan:
    let volume = bailout.gas_volume_plan.as_ref().expect("gas volume plan");
    assert_close(volume.rmv_liter_per_min, 35.0);
    assert!(volume.total_surface_volume_liter > 0.0);
    assert_eq!(volume.gas_totals.len(), 3);
}
