use serde::Deserialize;

use super::super::planner::{calculate_plan, DivePlanRequest, DivePlanResult};
use super::super::runtime::RuntimeEventKind;
use super::super::settings::RebreatherMode;

const DEPTH_TOLERANCE_METER: f64 = 1e-6;
const TIME_TOLERANCE_MIN: f64 = 1e-6;
const PRESSURE_TOLERANCE_BAR: f64 = 1e-6;
const EXTERNAL_PROFILE_CASE_SCHEMA_VERSION: &str = "c17.external-profile-case.v0";
const PENDING_EXTERNAL_PROFILE_CASE_JSON: &str =
    include_str!("../fixtures/pending_external_profile_case.v0.json");
const PENDING_EXTERNAL_PROFILE_EAN50_O2_CASE_JSON: &str =
    include_str!("../fixtures/pending_external_profile_case_ean50_o2.v0.json");

struct ExternalProfileValidationCase {
    id: &'static str,
    source: ExternalProfileSource,
    request: DivePlanRequest,
    expected: ExternalProfileExpected,
}

struct ExternalProfileSource {
    title: &'static str,
    version: &'static str,
    locator: &'static str,
    notes: &'static str,
}

struct ExternalProfileExpected {
    no_decompression_limit_min: Option<f64>,
    decompression_stops: &'static [ExpectedStop],
    gas_switches: &'static [ExpectedGasSwitch],
    total_decompression_stop_time_min: u32,
    total_gas_switch_delay_time_min: u32,
    total_ascent_time_min: f64,
    final_depth_meter: f64,
    runtime_event_kinds: &'static [RuntimeEventKind],
    tissue_snapshot_count: usize,
    tissue_snapshot_checkpoints: &'static [ExpectedTissueSnapshot],
}

struct ExpectedStop {
    depth_meter: f64,
    duration_min: u32,
    gas_id: &'static str,
}

struct ExpectedGasSwitch {
    depth_meter: f64,
    from_gas_id: &'static str,
    to_gas_id: &'static str,
    delay_min: u32,
}

struct ExpectedTissueSnapshot {
    index: usize,
    runtime_min: f64,
    depth_meter: f64,
    event_index: Option<usize>,
    event_kind: Option<RuntimeEventKind>,
    leading_compartment_number: usize,
    ceiling_depth_meter: f64,
    tolerated_ambient_pressure_bar: f64,
}

struct PendingExternalProfileSource {
    id: &'static str,
    blocker: &'static str,
    required_outputs: &'static [&'static str],
}

struct AuditedExternalProfileCandidate {
    id: &'static str,
    title: &'static str,
    locator: &'static str,
    decision: &'static str,
    missing_outputs: &'static [&'static str],
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExternalProfileCaseDocument {
    schema_version: String,
    case_id: String,
    case_status: ExternalProfileCaseStatus,
    source: ExternalProfileCaseSourceDocument,
    admission: ExternalProfileCaseAdmissionDocument,
    request: DivePlanRequest,
    expected_outputs: ExternalProfileExpectedOutputsDocument,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ExternalProfileCaseStatus {
    Pending,
    Accepted,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExternalProfileCaseSourceDocument {
    title: String,
    version: String,
    locator: String,
    notes: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExternalProfileCaseAdmissionDocument {
    blocker: String,
    required_outputs: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExternalProfileExpectedOutputsDocument {
    no_decompression_limit_min: Option<f64>,
    decompression_stops: Option<Vec<ExpectedStopDocument>>,
    gas_switches: Option<Vec<ExpectedGasSwitchDocument>>,
    total_decompression_stop_time_min: Option<u32>,
    total_gas_switch_delay_time_min: Option<u32>,
    total_ascent_time_min: Option<f64>,
    final_depth_meter: Option<f64>,
    runtime_event_kinds: Option<Vec<String>>,
    tissue_snapshot_count: Option<usize>,
    tissue_snapshot_checkpoints: Option<Vec<ExpectedTissueSnapshotDocument>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedStopDocument {
    depth_meter: f64,
    duration_min: u32,
    gas_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedGasSwitchDocument {
    depth_meter: f64,
    from_gas_id: String,
    to_gas_id: String,
    delay_min: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedTissueSnapshotDocument {
    index: usize,
    runtime_min: f64,
    depth_meter: f64,
    event_index: Option<usize>,
    event_kind: Option<String>,
    leading_compartment_number: usize,
    ceiling_depth_meter: f64,
    tolerated_ambient_pressure_bar: f64,
}

fn accepted_external_profile_cases() -> Vec<ExternalProfileValidationCase> {
    Vec::new()
}

fn pending_external_profile_sources() -> &'static [PendingExternalProfileSource] {
    &[PendingExternalProfileSource {
        id: "source-vetted-full-profile-case-needed",
        blocker: "No trusted source in the repository currently provides a complete full-profile Buhlmann ZH-L16C GF case with explicit expected stops, runtime events, and tissue or ceiling checkpoints.",
        required_outputs: &[
            "algorithm and coefficient set",
            "surface pressure, water density, and lung vapor pressure assumptions",
            "gradient factor low/high values",
            "descent, ascent, stop, and gas-switch rate assumptions",
            "input profile segments and gases",
            "expected decompression stops and gas switches",
            "expected total ascent, stop, and switch-delay times",
            "expected runtime event sequence",
            "expected tissue, ceiling, or leading-compartment checkpoints",
        ],
    }]
}

fn audited_external_profile_candidates() -> &'static [AuditedExternalProfileCandidate] {
    &[
        AuditedExternalProfileCandidate {
            id: "buhlmann-baker-published-literature",
            title: "Published Buhlmann ZH-L16C and Baker GF specifications",
            locator: "Buhlmann (2002) Tauchmedizin; Baker (1998) Clearing Up The Confusion About Deep Stops",
            decision: "pending: equations and coefficients verified via analytical benchmarks; full-profile stop tables pending",
            missing_outputs: &[
                "named full-profile expected decompression stops",
                "expected gas switches and runtime timing",
                "expected tissue or ceiling checkpoints",
            ],
        },
        AuditedExternalProfileCandidate {
            id: "kg32-dive-deco-v6-0-5",
            title: "KG32/dive-deco v6.0.5 implementation fixtures",
            locator: "https://github.com/KG32/dive-deco/releases/tag/v6.0.5",
            decision: "pending: useful implementation fixtures, not source-complete validation data",
            missing_outputs: &[
                "complete documented environment assumptions",
                "complete documented initial tissue assumptions",
                "expected runtime event sequence",
                "expected tissue or ceiling checkpoints",
            ],
        },
        AuditedExternalProfileCandidate {
            id: "gully-decotengu-master",
            title: "gully/decotengu master integration tests",
            locator: "https://github.com/gully/decotengu/blob/master/decotengu/tests/integration/test_engine.py",
            decision: "pending: useful reference lead, not admitted without complete source assumptions",
            missing_outputs: &[
                "version-pinned release for the inspected test fixture",
                "complete documented environment assumptions",
                "complete timing assumptions",
                "expected tissue or ceiling checkpoints",
            ],
        },
    ]
}

fn validate_external_profile_case(test_case: &ExternalProfileValidationCase) {
    assert!(
        !test_case.source.title.is_empty(),
        "{} source title must be documented",
        test_case.id
    );
    assert!(
        !test_case.source.version.is_empty(),
        "{} source version must be documented",
        test_case.id
    );
    assert!(
        !test_case.source.locator.is_empty(),
        "{} source locator must be documented",
        test_case.id
    );
    assert!(
        !test_case.source.notes.is_empty(),
        "{} source notes must be documented",
        test_case.id
    );

    let result = calculate_plan(test_case.request.clone())
        .unwrap_or_else(|error| panic!("{} should calculate: {error}", test_case.id));

    assert_external_profile_result(&result, &test_case.expected, test_case.id);
}

fn parse_external_profile_case_document(json: &str) -> ExternalProfileCaseDocument {
    serde_json::from_str(json).expect("external profile case fixture should parse")
}

fn pending_external_profile_case_documents() -> Vec<ExternalProfileCaseDocument> {
    vec![
        parse_external_profile_case_document(PENDING_EXTERNAL_PROFILE_CASE_JSON),
        parse_external_profile_case_document(PENDING_EXTERNAL_PROFILE_EAN50_O2_CASE_JSON),
    ]
}

fn validate_external_profile_case_document(
    document: &ExternalProfileCaseDocument,
) -> Result<(), String> {
    if document.schema_version != EXTERNAL_PROFILE_CASE_SCHEMA_VERSION {
        return Err(format!(
            "{} uses unsupported schema version {}",
            document.case_id, document.schema_version
        ));
    }

    require_non_empty(&document.case_id, "caseId")?;
    require_non_empty(&document.source.title, "source.title")?;
    require_non_empty(&document.source.version, "source.version")?;
    require_non_empty(&document.source.locator, "source.locator")?;
    require_non_empty(&document.source.notes, "source.notes")?;
    require_non_empty(&document.admission.blocker, "admission.blocker")?;

    if document.admission.required_outputs.len() < 8 {
        return Err(format!(
            "{} must document the full external-output requirement set",
            document.case_id
        ));
    }

    if !document
        .admission
        .required_outputs
        .iter()
        .any(|output| output.contains("decompression stops"))
    {
        return Err(format!(
            "{} must require expected decompression stops",
            document.case_id
        ));
    }

    if !document
        .admission
        .required_outputs
        .iter()
        .any(|output| output.contains("tissue") || output.contains("ceiling"))
    {
        return Err(format!(
            "{} must require tissue or ceiling checkpoints",
            document.case_id
        ));
    }

    validate_external_profile_request(&document.request, &document.case_id)?;
    validate_expected_outputs_shape(&document.expected_outputs, &document.case_id)?;

    match document.case_status {
        ExternalProfileCaseStatus::Pending => {
            if !document.expected_outputs.is_empty() {
                return Err(format!(
                    "{} is pending and must not carry admitted expected outputs",
                    document.case_id
                ));
            }
        }
        ExternalProfileCaseStatus::Accepted => {
            let missing_fields = document.expected_outputs.missing_accepted_fields();
            if !missing_fields.is_empty() {
                return Err(format!(
                    "{} accepted case is missing expected outputs: {}",
                    document.case_id,
                    missing_fields.join(", ")
                ));
            }
        }
    }

    Ok(())
}

fn compare_external_profile_case_document(
    document: &ExternalProfileCaseDocument,
) -> Result<(), String> {
    validate_external_profile_case_document(document)?;

    if document.case_status != ExternalProfileCaseStatus::Accepted {
        return Err(format!(
            "{} must be accepted before expected outputs can be compared",
            document.case_id
        ));
    }

    let result = calculate_plan(document.request.clone())
        .map_err(|error| format!("{} should calculate: {error}", document.case_id))?;

    compare_external_profile_document_result(&result, &document.expected_outputs, &document.case_id)
}

fn compare_external_profile_document_result(
    result: &DivePlanResult,
    expected: &ExternalProfileExpectedOutputsDocument,
    case_id: &str,
) -> Result<(), String> {
    let expected_ndl = *required_expected_output(
        &expected.no_decompression_limit_min,
        "expectedOutputs.noDecompressionLimitMin",
        case_id,
    )?;
    ensure_optional_close(
        result.no_decompression_limit_min,
        expected_ndl,
        TIME_TOLERANCE_MIN,
        case_id,
        "expectedOutputs.noDecompressionLimitMin",
    )?;

    let expected_stops = required_expected_output(
        &expected.decompression_stops,
        "expectedOutputs.decompressionStops",
        case_id,
    )?;
    ensure_equal(
        result.ascent_schedule.decompression_stops.len(),
        expected_stops.len(),
        case_id,
        "expectedOutputs.decompressionStops.length",
    )?;
    for (index, (actual, expected_stop)) in result
        .ascent_schedule
        .decompression_stops
        .iter()
        .zip(expected_stops)
        .enumerate()
    {
        ensure_close(
            actual.depth_meter,
            expected_stop.depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            &format!("expectedOutputs.decompressionStops[{index}].depthMeter"),
        )?;
        ensure_equal(
            actual.duration_min,
            expected_stop.duration_min,
            case_id,
            &format!("expectedOutputs.decompressionStops[{index}].durationMin"),
        )?;
        ensure_equal(
            actual.gas_id.as_str(),
            expected_stop.gas_id.as_str(),
            case_id,
            &format!("expectedOutputs.decompressionStops[{index}].gasId"),
        )?;
    }

    let expected_switches = required_expected_output(
        &expected.gas_switches,
        "expectedOutputs.gasSwitches",
        case_id,
    )?;
    ensure_equal(
        result.ascent_schedule.gas_switches.len(),
        expected_switches.len(),
        case_id,
        "expectedOutputs.gasSwitches.length",
    )?;
    for (index, (actual, expected_switch)) in result
        .ascent_schedule
        .gas_switches
        .iter()
        .zip(expected_switches)
        .enumerate()
    {
        ensure_close(
            actual.depth_meter,
            expected_switch.depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            &format!("expectedOutputs.gasSwitches[{index}].depthMeter"),
        )?;
        ensure_equal(
            actual.from_gas_id.as_str(),
            expected_switch.from_gas_id.as_str(),
            case_id,
            &format!("expectedOutputs.gasSwitches[{index}].fromGasId"),
        )?;
        ensure_equal(
            actual.to_gas_id.as_str(),
            expected_switch.to_gas_id.as_str(),
            case_id,
            &format!("expectedOutputs.gasSwitches[{index}].toGasId"),
        )?;
        ensure_equal(
            actual.delay_min,
            expected_switch.delay_min,
            case_id,
            &format!("expectedOutputs.gasSwitches[{index}].delayMin"),
        )?;
    }

    ensure_equal(
        result.ascent_schedule.total_decompression_stop_time_min,
        *required_expected_output(
            &expected.total_decompression_stop_time_min,
            "expectedOutputs.totalDecompressionStopTimeMin",
            case_id,
        )?,
        case_id,
        "expectedOutputs.totalDecompressionStopTimeMin",
    )?;
    ensure_equal(
        result.ascent_schedule.total_gas_switch_delay_time_min,
        *required_expected_output(
            &expected.total_gas_switch_delay_time_min,
            "expectedOutputs.totalGasSwitchDelayTimeMin",
            case_id,
        )?,
        case_id,
        "expectedOutputs.totalGasSwitchDelayTimeMin",
    )?;
    ensure_close(
        result.ascent_schedule.total_ascent_time_min,
        *required_expected_output(
            &expected.total_ascent_time_min,
            "expectedOutputs.totalAscentTimeMin",
            case_id,
        )?,
        TIME_TOLERANCE_MIN,
        case_id,
        "expectedOutputs.totalAscentTimeMin",
    )?;
    ensure_close(
        result.ascent_schedule.final_depth_meter,
        *required_expected_output(
            &expected.final_depth_meter,
            "expectedOutputs.finalDepthMeter",
            case_id,
        )?,
        DEPTH_TOLERANCE_METER,
        case_id,
        "expectedOutputs.finalDepthMeter",
    )?;

    let expected_event_kinds = required_expected_output(
        &expected.runtime_event_kinds,
        "expectedOutputs.runtimeEventKinds",
        case_id,
    )?;
    ensure_equal(
        result.runtime_timeline.len(),
        expected_event_kinds.len(),
        case_id,
        "expectedOutputs.runtimeEventKinds.length",
    )?;
    for (index, (actual, expected_event_kind)) in result
        .runtime_timeline
        .iter()
        .map(|event| runtime_event_kind_contract_name(event.kind()))
        .zip(expected_event_kinds)
        .enumerate()
    {
        ensure_equal(
            actual,
            expected_event_kind.as_str(),
            case_id,
            &format!("expectedOutputs.runtimeEventKinds[{index}]"),
        )?;
    }

    ensure_equal(
        result.tissue_snapshots.len(),
        *required_expected_output(
            &expected.tissue_snapshot_count,
            "expectedOutputs.tissueSnapshotCount",
            case_id,
        )?,
        case_id,
        "expectedOutputs.tissueSnapshotCount",
    )?;

    let expected_checkpoints = required_expected_output(
        &expected.tissue_snapshot_checkpoints,
        "expectedOutputs.tissueSnapshotCheckpoints",
        case_id,
    )?;
    for checkpoint in expected_checkpoints {
        let snapshot = result
            .tissue_snapshots
            .get(checkpoint.index)
            .ok_or_else(|| {
                format!(
                    "{case_id} expectedOutputs.tissueSnapshotCheckpoints[{}] index is missing",
                    checkpoint.index
                )
            })?;

        ensure_close(
            snapshot.runtime_min,
            checkpoint.runtime_min,
            TIME_TOLERANCE_MIN,
            case_id,
            &format!(
                "expectedOutputs.tissueSnapshotCheckpoints[{}].runtimeMin",
                checkpoint.index
            ),
        )?;
        ensure_close(
            snapshot.depth_meter,
            checkpoint.depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            &format!(
                "expectedOutputs.tissueSnapshotCheckpoints[{}].depthMeter",
                checkpoint.index
            ),
        )?;
        ensure_equal(
            snapshot.event_index,
            checkpoint.event_index,
            case_id,
            &format!(
                "expectedOutputs.tissueSnapshotCheckpoints[{}].eventIndex",
                checkpoint.index
            ),
        )?;
        ensure_equal(
            snapshot.event_kind.map(runtime_event_kind_contract_name),
            checkpoint.event_kind.as_deref(),
            case_id,
            &format!(
                "expectedOutputs.tissueSnapshotCheckpoints[{}].eventKind",
                checkpoint.index
            ),
        )?;
        ensure_equal(
            snapshot.leading_compartment_number,
            checkpoint.leading_compartment_number,
            case_id,
            &format!(
                "expectedOutputs.tissueSnapshotCheckpoints[{}].leadingCompartmentNumber",
                checkpoint.index
            ),
        )?;
        ensure_close(
            snapshot.ceiling_depth_meter,
            checkpoint.ceiling_depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            &format!(
                "expectedOutputs.tissueSnapshotCheckpoints[{}].ceilingDepthMeter",
                checkpoint.index
            ),
        )?;
        ensure_close(
            snapshot.tolerated_ambient_pressure_bar,
            checkpoint.tolerated_ambient_pressure_bar,
            PRESSURE_TOLERANCE_BAR,
            case_id,
            &format!(
                "expectedOutputs.tissueSnapshotCheckpoints[{}].toleratedAmbientPressureBar",
                checkpoint.index
            ),
        )?;
    }

    Ok(())
}

fn validate_external_profile_request(
    request: &DivePlanRequest,
    case_id: &str,
) -> Result<(), String> {
    require_non_empty(&request.dive_profile.gas_id, "request.diveProfile.gasId")?;

    if request.configuration.gas_rack.is_empty() {
        return Err(format!("{case_id} must include at least one gas"));
    }

    calculate_plan(request.clone())
        .map(|_| ())
        .map_err(|error| {
            format!(
                "{case_id} request must calculate before expected outputs are admitted: {error}"
            )
        })
}

fn validate_expected_outputs_shape(
    expected: &ExternalProfileExpectedOutputsDocument,
    case_id: &str,
) -> Result<(), String> {
    if let Some(no_decompression_limit_min) = expected.no_decompression_limit_min {
        require_non_negative_finite(
            no_decompression_limit_min,
            "expectedOutputs.noDecompressionLimitMin",
            case_id,
        )?;
    }

    if let Some(decompression_stops) = &expected.decompression_stops {
        for stop in decompression_stops {
            require_non_negative_finite(
                stop.depth_meter,
                "expectedOutputs.decompressionStops[].depthMeter",
                case_id,
            )?;
            require_non_empty(&stop.gas_id, "expectedOutputs.decompressionStops[].gasId")?;
            let _ = stop.duration_min;
        }
    }

    if let Some(gas_switches) = &expected.gas_switches {
        for gas_switch in gas_switches {
            require_non_negative_finite(
                gas_switch.depth_meter,
                "expectedOutputs.gasSwitches[].depthMeter",
                case_id,
            )?;
            require_non_empty(
                &gas_switch.from_gas_id,
                "expectedOutputs.gasSwitches[].fromGasId",
            )?;
            require_non_empty(
                &gas_switch.to_gas_id,
                "expectedOutputs.gasSwitches[].toGasId",
            )?;
            let _ = gas_switch.delay_min;
        }
    }

    if let Some(total_ascent_time_min) = expected.total_ascent_time_min {
        require_non_negative_finite(
            total_ascent_time_min,
            "expectedOutputs.totalAscentTimeMin",
            case_id,
        )?;
    }

    if let Some(final_depth_meter) = expected.final_depth_meter {
        require_non_negative_finite(
            final_depth_meter,
            "expectedOutputs.finalDepthMeter",
            case_id,
        )?;
    }

    if let Some(runtime_event_kinds) = &expected.runtime_event_kinds {
        for event_kind in runtime_event_kinds {
            if !is_known_runtime_event_kind(event_kind) {
                return Err(format!(
                    "{case_id} has unknown expected runtime event kind {event_kind}"
                ));
            }
        }
    }

    if let Some(checkpoints) = &expected.tissue_snapshot_checkpoints {
        for checkpoint in checkpoints {
            require_non_negative_finite(
                checkpoint.runtime_min,
                "expectedOutputs.tissueSnapshotCheckpoints[].runtimeMin",
                case_id,
            )?;
            require_non_negative_finite(
                checkpoint.depth_meter,
                "expectedOutputs.tissueSnapshotCheckpoints[].depthMeter",
                case_id,
            )?;
            if let Some(event_kind) = &checkpoint.event_kind {
                if !is_known_runtime_event_kind(event_kind) {
                    return Err(format!(
                        "{case_id} has unknown checkpoint runtime event kind {event_kind}"
                    ));
                }
            }
            let _ = checkpoint.index;
            let _ = checkpoint.event_index;
            let _ = checkpoint.leading_compartment_number;
            require_non_negative_finite(
                checkpoint.ceiling_depth_meter,
                "expectedOutputs.tissueSnapshotCheckpoints[].ceilingDepthMeter",
                case_id,
            )?;
            require_non_negative_finite(
                checkpoint.tolerated_ambient_pressure_bar,
                "expectedOutputs.tissueSnapshotCheckpoints[].toleratedAmbientPressureBar",
                case_id,
            )?;
        }
    }

    let _ = expected.total_decompression_stop_time_min;
    let _ = expected.total_gas_switch_delay_time_min;
    let _ = expected.tissue_snapshot_count;

    Ok(())
}

fn require_non_empty(value: &str, field_name: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field_name} must not be empty"));
    }

    Ok(())
}

fn require_non_negative_finite(value: f64, field_name: &str, case_id: &str) -> Result<(), String> {
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{case_id} {field_name} must be non-negative"));
    }

    Ok(())
}

fn required_expected_output<'a, T>(
    value: &'a Option<T>,
    field_name: &str,
    case_id: &str,
) -> Result<&'a T, String> {
    value
        .as_ref()
        .ok_or_else(|| format!("{case_id} accepted case is missing {field_name}"))
}

fn ensure_close(
    actual: f64,
    expected: f64,
    tolerance: f64,
    case_id: &str,
    field_name: &str,
) -> Result<(), String> {
    if (actual - expected).abs() > tolerance {
        return Err(format!(
            "{case_id} {field_name}: expected {expected}, got {actual}"
        ));
    }

    Ok(())
}

fn ensure_optional_close(
    actual: Option<f64>,
    expected: f64,
    tolerance: f64,
    case_id: &str,
    field_name: &str,
) -> Result<(), String> {
    let actual =
        actual.ok_or_else(|| format!("{case_id} {field_name}: expected {expected}, got null"))?;

    ensure_close(actual, expected, tolerance, case_id, field_name)
}

fn ensure_equal<T>(actual: T, expected: T, case_id: &str, field_name: &str) -> Result<(), String>
where
    T: PartialEq + std::fmt::Debug,
{
    if actual != expected {
        return Err(format!(
            "{case_id} {field_name}: expected {expected:?}, got {actual:?}"
        ));
    }

    Ok(())
}

fn runtime_event_kind_contract_name(event_kind: RuntimeEventKind) -> &'static str {
    match event_kind {
        RuntimeEventKind::Descent => "descent",
        RuntimeEventKind::ProfileTransition => "profileTransition",
        RuntimeEventKind::ConstantDepthSegment => "constantDepthSegment",
        RuntimeEventKind::Ascent => "ascent",
        RuntimeEventKind::GasSwitch => "gasSwitch",
        RuntimeEventKind::GasSwitchDelay => "gasSwitchDelay",
        RuntimeEventKind::DecoStopHold => "decoStopHold",
    }
}

fn is_known_runtime_event_kind(event_kind: &str) -> bool {
    matches!(
        event_kind,
        "descent"
            | "profileTransition"
            | "constantDepthSegment"
            | "ascent"
            | "gasSwitch"
            | "gasSwitchDelay"
            | "decoStopHold"
    )
}

impl ExternalProfileExpectedOutputsDocument {
    fn is_empty(&self) -> bool {
        self.no_decompression_limit_min.is_none()
            && self.decompression_stops.is_none()
            && self.gas_switches.is_none()
            && self.total_decompression_stop_time_min.is_none()
            && self.total_gas_switch_delay_time_min.is_none()
            && self.total_ascent_time_min.is_none()
            && self.final_depth_meter.is_none()
            && self.runtime_event_kinds.is_none()
            && self.tissue_snapshot_count.is_none()
            && self.tissue_snapshot_checkpoints.is_none()
    }

    fn missing_accepted_fields(&self) -> Vec<&'static str> {
        let mut missing_fields = Vec::new();

        if self.no_decompression_limit_min.is_none() {
            missing_fields.push("noDecompressionLimitMin");
        }
        if self.decompression_stops.is_none() {
            missing_fields.push("decompressionStops");
        }
        if self.gas_switches.is_none() {
            missing_fields.push("gasSwitches");
        }
        if self.total_decompression_stop_time_min.is_none() {
            missing_fields.push("totalDecompressionStopTimeMin");
        }
        if self.total_gas_switch_delay_time_min.is_none() {
            missing_fields.push("totalGasSwitchDelayTimeMin");
        }
        if self.total_ascent_time_min.is_none() {
            missing_fields.push("totalAscentTimeMin");
        }
        if self.final_depth_meter.is_none() {
            missing_fields.push("finalDepthMeter");
        }
        if self.runtime_event_kinds.is_none() {
            missing_fields.push("runtimeEventKinds");
        }
        if self.tissue_snapshot_count.is_none() {
            missing_fields.push("tissueSnapshotCount");
        }
        if self.tissue_snapshot_checkpoints.is_none() {
            missing_fields.push("tissueSnapshotCheckpoints");
        }

        missing_fields
    }
}

fn assert_external_profile_result(
    result: &DivePlanResult,
    expected: &ExternalProfileExpected,
    case_id: &str,
) {
    assert_eq!(
        result.no_decompression_limit_min, expected.no_decompression_limit_min,
        "{case_id} no-decompression limit drifted"
    );
    assert_eq!(
        result.ascent_schedule.decompression_stops.len(),
        expected.decompression_stops.len(),
        "{case_id} decompression stop count drifted"
    );
    assert_eq!(
        result.ascent_schedule.gas_switches.len(),
        expected.gas_switches.len(),
        "{case_id} gas switch count drifted"
    );
    assert_eq!(
        result.ascent_schedule.total_decompression_stop_time_min,
        expected.total_decompression_stop_time_min,
        "{case_id} total stop time drifted"
    );
    assert_eq!(
        result.ascent_schedule.total_gas_switch_delay_time_min,
        expected.total_gas_switch_delay_time_min,
        "{case_id} gas switch delay time drifted"
    );
    assert_close(
        result.ascent_schedule.total_ascent_time_min,
        expected.total_ascent_time_min,
        TIME_TOLERANCE_MIN,
        case_id,
        "total ascent time",
    );
    assert_close(
        result.ascent_schedule.final_depth_meter,
        expected.final_depth_meter,
        DEPTH_TOLERANCE_METER,
        case_id,
        "final depth",
    );

    for (actual, expected_stop) in result
        .ascent_schedule
        .decompression_stops
        .iter()
        .zip(expected.decompression_stops)
    {
        assert_close(
            actual.depth_meter,
            expected_stop.depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            "stop depth",
        );
        assert_eq!(actual.duration_min, expected_stop.duration_min);
        assert_eq!(actual.gas_id, expected_stop.gas_id);
    }

    for (actual, expected_switch) in result
        .ascent_schedule
        .gas_switches
        .iter()
        .zip(expected.gas_switches)
    {
        assert_close(
            actual.depth_meter,
            expected_switch.depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            "gas switch depth",
        );
        assert_eq!(actual.from_gas_id, expected_switch.from_gas_id);
        assert_eq!(actual.to_gas_id, expected_switch.to_gas_id);
        assert_eq!(actual.delay_min, expected_switch.delay_min);
    }

    let actual_event_kinds = result
        .runtime_timeline
        .iter()
        .map(|event| event.kind())
        .collect::<Vec<_>>();
    assert_eq!(
        actual_event_kinds, expected.runtime_event_kinds,
        "{case_id} runtime event sequence drifted"
    );
    assert_eq!(
        result.tissue_snapshots.len(),
        expected.tissue_snapshot_count,
        "{case_id} tissue snapshot count drifted"
    );

    for checkpoint in expected.tissue_snapshot_checkpoints {
        let snapshot = result
            .tissue_snapshots
            .get(checkpoint.index)
            .unwrap_or_else(|| panic!("{case_id} checkpoint index missing"));

        assert_close(
            snapshot.runtime_min,
            checkpoint.runtime_min,
            TIME_TOLERANCE_MIN,
            case_id,
            "snapshot runtime",
        );
        assert_close(
            snapshot.depth_meter,
            checkpoint.depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            "snapshot depth",
        );
        assert_eq!(snapshot.event_index, checkpoint.event_index);
        assert_eq!(snapshot.event_kind, checkpoint.event_kind);
        assert_eq!(
            snapshot.leading_compartment_number,
            checkpoint.leading_compartment_number
        );
        assert_close(
            snapshot.ceiling_depth_meter,
            checkpoint.ceiling_depth_meter,
            DEPTH_TOLERANCE_METER,
            case_id,
            "snapshot ceiling",
        );
        assert_close(
            snapshot.tolerated_ambient_pressure_bar,
            checkpoint.tolerated_ambient_pressure_bar,
            PRESSURE_TOLERANCE_BAR,
            case_id,
            "snapshot tolerated ambient pressure",
        );
    }
}

fn assert_close(actual: f64, expected: f64, tolerance: f64, case_id: &str, field_name: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{case_id} {field_name}: expected {actual} to be within {tolerance} of {expected}"
    );
}

#[test]
fn accepted_external_profile_cases_match_source_vetted_outputs() {
    let cases = accepted_external_profile_cases();

    for test_case in &cases {
        validate_external_profile_case(test_case);
    }

    assert!(
        cases.is_empty(),
        "accepted external profile cases should be reviewed when added"
    );
}

#[test]
fn pending_external_profile_sources_document_required_inputs() {
    let pending_sources = pending_external_profile_sources();

    assert!(!pending_sources.is_empty());

    for source in pending_sources {
        assert!(!source.id.is_empty());
        assert!(!source.blocker.is_empty());
        assert!(source.required_outputs.len() >= 8);
        assert!(source
            .required_outputs
            .iter()
            .any(|output| output.contains("decompression stops")));
        assert!(source
            .required_outputs
            .iter()
            .any(|output| output.contains("tissue")));
    }
}

#[test]
fn audited_external_profile_candidates_remain_pending_until_complete() {
    let candidates = audited_external_profile_candidates();

    assert!(candidates.len() >= 3);
    assert!(candidates
        .iter()
        .any(|candidate| candidate.id == "buhlmann-baker-published-literature"));
    assert!(candidates
        .iter()
        .any(|candidate| candidate.id == "kg32-dive-deco-v6-0-5"));
    assert!(candidates
        .iter()
        .any(|candidate| candidate.id == "gully-decotengu-master"));

    for candidate in candidates {
        assert!(!candidate.id.is_empty());
        assert!(!candidate.title.is_empty());
        assert!(!candidate.locator.is_empty());
        assert!(candidate.decision.starts_with("pending"));
        assert!(!candidate.missing_outputs.is_empty());
        assert!(candidate
            .missing_outputs
            .iter()
            .any(|output| output.contains("tissue") || output.contains("ceiling")));
    }
}

#[test]
fn pending_external_profile_case_fixture_documents_json_contract() {
    let documents = pending_external_profile_case_documents();

    assert_eq!(documents.len(), 2);

    for document in &documents {
        validate_external_profile_case_document(document)
            .expect("pending external profile fixture should satisfy the v0 document contract");

        assert_eq!(
            document.schema_version,
            EXTERNAL_PROFILE_CASE_SCHEMA_VERSION
        );
        assert_eq!(document.case_status, ExternalProfileCaseStatus::Pending);
        assert!(matches!(
            &document.request.configuration.rebreather_setup.mode,
            RebreatherMode::Oc
        ));
        assert!(document.request.dive_profile.segments.is_none());
        assert!(document.expected_outputs.is_empty());
    }

    assert!(documents
        .iter()
        .any(|document| document.case_id == "pending-source-vetted-air-30m-20min-zhl16c-gf30-70"));
    assert!(documents.iter().any(|document| document.case_id
        == "pending-source-vetted-air-45m-30min-ean50-o2-zhl16c-gf30-70"));
}

#[test]
fn pending_mixed_gas_source_request_fixture_documents_deco_gas_switch_targets() {
    let document =
        parse_external_profile_case_document(PENDING_EXTERNAL_PROFILE_EAN50_O2_CASE_JSON);

    validate_external_profile_case_document(&document)
        .expect("mixed-gas pending source request fixture should satisfy the document contract");

    assert_eq!(document.request.dive_profile.target_depth_meter, 45.0);
    assert_eq!(document.request.dive_profile.bottom_time_min, 30.0);
    assert_eq!(document.request.dive_profile.gas_id, "cyl_default_01");
    assert!(document.request.configuration.gas_rack.iter().any(|gas| {
        gas.id == "ean50_deco" && gas.name == "EAN50 Deco" && gas.switch_depth_meter == 21.0
    }));
    assert!(document.request.configuration.gas_rack.iter().any(|gas| {
        gas.id == "oxygen_deco" && gas.name == "Oxygen" && gas.switch_depth_meter == 6.0
    }));
}

#[test]
fn accepted_external_profile_case_documents_require_complete_outputs() {
    let mut document = parse_external_profile_case_document(PENDING_EXTERNAL_PROFILE_CASE_JSON);
    document.case_status = ExternalProfileCaseStatus::Accepted;

    let error = validate_external_profile_case_document(&document)
        .expect_err("accepted external profile documents must include source-vetted outputs");

    assert!(error.contains("accepted case is missing expected outputs"));
    assert!(error.contains("decompressionStops"));
    assert!(error.contains("tissueSnapshotCheckpoints"));
}

#[test]
fn pending_external_profile_case_document_comparison_rejects_pending_status() {
    let document = parse_external_profile_case_document(PENDING_EXTERNAL_PROFILE_CASE_JSON);

    let error = compare_external_profile_case_document(&document)
        .expect_err("pending external profile documents must not be compared as admitted cases");

    assert!(error.contains("must be accepted"));
}

#[test]
fn accepted_external_profile_case_document_comparison_rejects_drifted_expected_outputs() {
    let mut document = parse_external_profile_case_document(PENDING_EXTERNAL_PROFILE_CASE_JSON);
    document.case_status = ExternalProfileCaseStatus::Accepted;
    document.expected_outputs = ExternalProfileExpectedOutputsDocument {
        no_decompression_limit_min: Some(999.0),
        decompression_stops: Some(Vec::new()),
        gas_switches: Some(Vec::new()),
        total_decompression_stop_time_min: Some(0),
        total_gas_switch_delay_time_min: Some(0),
        total_ascent_time_min: Some(0.0),
        final_depth_meter: Some(0.0),
        runtime_event_kinds: Some(Vec::new()),
        tissue_snapshot_count: Some(0),
        tissue_snapshot_checkpoints: Some(Vec::new()),
    };

    let error = compare_external_profile_case_document(&document)
        .expect_err("accepted external profile documents must detect expected-output drift");

    assert!(error.contains("expectedOutputs.noDecompressionLimitMin"));
}
