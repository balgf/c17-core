use super::runtime::{RuntimeEventKind, RuntimeExposure};

const CNS_MIN_TRACKED_OXYGEN_BAR: f64 = 0.5;
const CNS_LIMIT_TABLE: [(f64, f64); 11] = [
    (0.6, 720.0),
    (0.7, 570.0),
    (0.8, 450.0),
    (0.9, 360.0),
    (1.0, 300.0),
    (1.1, 240.0),
    (1.2, 210.0),
    (1.3, 180.0),
    (1.4, 150.0),
    (1.5, 120.0),
    (1.6, 45.0),
];

/// Standard single-day pulmonary oxygen toxicity exposure limit (`850 OTU`).
pub const OTU_ONE_DAY_LIMIT: f64 = 850.0;

/// Standard NOAA CNS oxygen toxicity surface-interval half-time in minutes (`90 min`).
pub const CNS_SURFACE_HALF_TIME_MIN: f64 = 90.0;

/// Oxygen toxicity dose accrued during a single runtime event.
#[derive(Debug, Clone, PartialEq)]
pub struct OxygenToxicityPoint {
    /// Zero-based index of the corresponding event in the runtime timeline.
    pub event_index: usize,
    /// Classification of the runtime event.
    pub event_kind: RuntimeEventKind,
    /// Representative maximum inspired oxygen partial pressure during the event in bar.
    pub oxygen_bar: f64,
    /// Duration of the event in minutes, or `None` for instantaneous events (e.g., gas switch).
    pub duration_min: Option<f64>,
    /// Central Nervous System (CNS) toxicity accrued during this event (percentage points).
    pub cns_percent: f64,
    /// Pulmonary Oxygen Toxicity Units (OTU) accrued during this event.
    pub otu: f64,
}

/// Aggregated oxygen toxicity summary across a complete dive exposure timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct OxygenToxicityProjection {
    /// Per-event oxygen toxicity breakdown.
    pub points: Vec<OxygenToxicityPoint>,
    /// Cumulative CNS toxicity percentage across all events.
    pub total_cns_percent: f64,
    /// Cumulative pulmonary OTU dose across all events.
    pub total_otu: f64,
    /// Peak inspired oxygen partial pressure observed in bar.
    pub max_oxygen_bar: f64,
    /// Reference daily pulmonary OTU limit (`OTU_ONE_DAY_LIMIT`).
    pub otu_limit: f64,
    /// `true` when `total_cns_percent > 100.0` or `total_otu > otu_limit`.
    pub dose_exceeded: bool,
}

fn interpolated_cns_limit_min(oxygen_bar: f64) -> f64 {
    if oxygen_bar < CNS_MIN_TRACKED_OXYGEN_BAR {
        return f64::INFINITY;
    }

    if oxygen_bar < CNS_LIMIT_TABLE[0].0 {
        // Erik Baker Segment 1 linear continuation down to 0.5 bar:
        // Slope = (570 - 720) / (0.7 - 0.6) = -1500 min/bar
        return 720.0 + (0.6 - oxygen_bar) * 1500.0;
    }

    for pair in CNS_LIMIT_TABLE.windows(2) {
        let lower = pair[0];
        let upper = pair[1];

        if oxygen_bar <= upper.0 {
            let ratio = (oxygen_bar - lower.0) / (upper.0 - lower.0);
            return lower.1 + ratio * (upper.1 - lower.1);
        }
    }

    // Log-linear extrapolation above 1.6 bar based on the 1.5 -> 1.6 bar (120 -> 45 min) segment:
    // limit = 45.0 * (45.0 / 120.0)^((pO2 - 1.6) / 0.1)
    let ratio = 45.0_f64 / 120.0_f64;
    45.0 * ratio.powf((oxygen_bar - 1.6) / 0.1)
}

/// Applies standard NOAA exponential CNS% decay over a surface interval (90-minute half-time).
pub fn decay_cns_percent_for_surface_interval(cns_percent: f64, surface_interval_min: f64) -> f64 {
    if !cns_percent.is_finite() || cns_percent <= 0.0 {
        return 0.0;
    }
    if !surface_interval_min.is_finite() || surface_interval_min <= 0.0 {
        return cns_percent;
    }

    cns_percent * 0.5_f64.powf(surface_interval_min / CNS_SURFACE_HALF_TIME_MIN)
}

/// Calculates Central Nervous System (CNS) toxicity percentage for a constant pO2 exposure duration.
///
/// Uses the NOAA CNS single-exposure limit table with linear interpolation between table rows
/// and exponential extrapolation above 1.6 bar.
///
/// # Example
///
/// ```
/// use c17_core::cns_percent_for_exposure;
///
/// // 45 minutes at 1.6 bar equals 100% of the NOAA single-exposure CNS limit.
/// let cns = cns_percent_for_exposure(1.6, 45.0);
/// assert!((cns - 100.0).abs() < 1e-9);
/// ```
pub fn cns_percent_for_exposure(oxygen_bar: f64, duration_min: f64) -> f64 {
    if oxygen_bar <= CNS_MIN_TRACKED_OXYGEN_BAR || duration_min <= 0.0 {
        return 0.0;
    }

    (duration_min / interpolated_cns_limit_min(oxygen_bar)) * 100.0
}

/// Calculates Central Nervous System (CNS) toxicity percentage for a linear pO2 ramp exposure.
///
/// Computes the exact analytical integral across NOAA table intervals.
pub fn cns_percent_for_linear_exposure(
    start_oxygen_bar: f64,
    end_oxygen_bar: f64,
    duration_min: f64,
) -> f64 {
    if duration_min <= 0.0 {
        return 0.0;
    }

    if (start_oxygen_bar - end_oxygen_bar).abs() <= 1e-9 {
        return cns_percent_for_exposure(start_oxygen_bar, duration_min);
    }

    if start_oxygen_bar <= CNS_MIN_TRACKED_OXYGEN_BAR
        && end_oxygen_bar <= CNS_MIN_TRACKED_OXYGEN_BAR
    {
        return 0.0;
    }

    let (p_start, p_end, active_duration) = if start_oxygen_bar < CNS_MIN_TRACKED_OXYGEN_BAR {
        let frac =
            (end_oxygen_bar - CNS_MIN_TRACKED_OXYGEN_BAR) / (end_oxygen_bar - start_oxygen_bar);
        (
            CNS_MIN_TRACKED_OXYGEN_BAR,
            end_oxygen_bar,
            duration_min * frac,
        )
    } else if end_oxygen_bar < CNS_MIN_TRACKED_OXYGEN_BAR {
        let frac =
            (start_oxygen_bar - CNS_MIN_TRACKED_OXYGEN_BAR) / (start_oxygen_bar - end_oxygen_bar);
        (
            start_oxygen_bar,
            CNS_MIN_TRACKED_OXYGEN_BAR,
            duration_min * frac,
        )
    } else {
        (start_oxygen_bar, end_oxygen_bar, duration_min)
    };

    let min_p = p_start.min(p_end);
    let max_p = p_start.max(p_end);
    let total_delta = max_p - min_p;
    if total_delta <= 1e-9 {
        return cns_percent_for_exposure(p_start, active_duration);
    }

    let knots = [0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6];
    let mut interior_knots = Vec::new();
    for &k in &knots {
        if k > min_p + 1e-9 && k < max_p - 1e-9 {
            interior_knots.push(k);
        }
    }

    let mut points = Vec::with_capacity(interior_knots.len() + 2);
    points.push(p_start);
    if p_start < p_end {
        points.extend(interior_knots);
    } else {
        interior_knots.reverse();
        points.extend(interior_knots);
    }
    points.push(p_end);

    let mut total_cns = 0.0;
    for interval in points.windows(2) {
        let p0 = interval[0];
        let p1 = interval[1];
        let leg_duration = active_duration * (p1 - p0).abs() / total_delta;
        let l0 = interpolated_cns_limit_min(p0);
        let l1 = interpolated_cns_limit_min(p1);

        if (l1 - l0).abs() <= 1e-9 {
            total_cns += (leg_duration / l0) * 100.0;
        } else if p0 > 1.6 && p1 > 1.6 {
            let k_dp = (l0 / l1).ln();
            total_cns += 100.0 * leg_duration * ((1.0 / l1) - (1.0 / l0)) / k_dp;
        } else {
            total_cns += 100.0 * leg_duration * (l1 / l0).ln() / (l1 - l0);
        }
    }

    total_cns
}

/// Calculates Oxygen Toxicity Units (OTU / UPTD) for an exposure.
///
/// Uses the Clark and Lambertsen formula: `duration * ((pO2 - 0.5) / 0.5) ^ (5/6)`.
pub fn otu_for_exposure(oxygen_bar: f64, duration_min: f64) -> f64 {
    if oxygen_bar <= CNS_MIN_TRACKED_OXYGEN_BAR || duration_min <= 0.0 {
        return 0.0;
    }

    duration_min * ((oxygen_bar - CNS_MIN_TRACKED_OXYGEN_BAR) / 0.5).powf(5.0 / 6.0)
}

/// Calculates Oxygen Toxicity Units (OTU / UPTD) for a linear pO2 ramp exposure.
///
/// Computes the exact analytical integral of the Clark and Lambertsen ramp equation.
pub fn otu_for_linear_exposure(
    start_oxygen_bar: f64,
    end_oxygen_bar: f64,
    duration_min: f64,
) -> f64 {
    if duration_min <= 0.0 {
        return 0.0;
    }

    if (start_oxygen_bar - end_oxygen_bar).abs() <= 1e-9 {
        return otu_for_exposure(start_oxygen_bar, duration_min);
    }

    if start_oxygen_bar <= CNS_MIN_TRACKED_OXYGEN_BAR
        && end_oxygen_bar <= CNS_MIN_TRACKED_OXYGEN_BAR
    {
        return 0.0;
    }

    let (p0, p1, active_duration) = if start_oxygen_bar < CNS_MIN_TRACKED_OXYGEN_BAR {
        let frac =
            (end_oxygen_bar - CNS_MIN_TRACKED_OXYGEN_BAR) / (end_oxygen_bar - start_oxygen_bar);
        (
            CNS_MIN_TRACKED_OXYGEN_BAR,
            end_oxygen_bar,
            duration_min * frac,
        )
    } else if end_oxygen_bar < CNS_MIN_TRACKED_OXYGEN_BAR {
        let frac =
            (start_oxygen_bar - CNS_MIN_TRACKED_OXYGEN_BAR) / (start_oxygen_bar - end_oxygen_bar);
        (
            start_oxygen_bar,
            CNS_MIN_TRACKED_OXYGEN_BAR,
            duration_min * frac,
        )
    } else {
        (start_oxygen_bar, end_oxygen_bar, duration_min)
    };

    let delta_p = (p1 - p0).abs();
    if delta_p <= 1e-9 {
        return otu_for_exposure(p0, active_duration);
    }

    let u0 = (p0 - CNS_MIN_TRACKED_OXYGEN_BAR) / 0.5;
    let u1 = (p1 - CNS_MIN_TRACKED_OXYGEN_BAR) / 0.5;

    let term0 = u0.powf(11.0 / 6.0);
    let term1 = u1.powf(11.0 / 6.0);

    (3.0 / 11.0) * (active_duration / delta_p) * (term1 - term0).abs()
}

/// Builds an accumulated timeline projection of CNS and OTU pulmonary doses across dive runtime exposures.
pub fn build_oxygen_toxicity_projection(
    exposures: &[RuntimeExposure],
) -> Option<OxygenToxicityProjection> {
    if exposures.is_empty() {
        return None;
    }

    let points = exposures
        .iter()
        .map(|exposure| {
            let duration_min = exposure.duration_min.unwrap_or(0.0);
            let (cns_percent, otu) = if duration_min <= 0.0 {
                (0.0, 0.0)
            } else if exposure.setpoint_profile.len() >= 2 {
                let mut cns = 0.0;
                let mut otu_val = 0.0;
                for window in exposure.setpoint_profile.windows(2) {
                    let w_duration =
                        (window[1].elapsed_time_min - window[0].elapsed_time_min).max(0.0);
                    cns += cns_percent_for_linear_exposure(
                        window[0].oxygen_bar,
                        window[1].oxygen_bar,
                        w_duration,
                    );
                    otu_val += otu_for_linear_exposure(
                        window[0].oxygen_bar,
                        window[1].oxygen_bar,
                        w_duration,
                    );
                }
                (cns, otu_val)
            } else {
                (
                    cns_percent_for_linear_exposure(
                        exposure.start_oxygen_bar,
                        exposure.end_oxygen_bar,
                        duration_min,
                    ),
                    otu_for_linear_exposure(
                        exposure.start_oxygen_bar,
                        exposure.end_oxygen_bar,
                        duration_min,
                    ),
                )
            };

            OxygenToxicityPoint {
                event_index: exposure.event_index,
                event_kind: exposure.event_kind,
                oxygen_bar: exposure.oxygen_bar,
                duration_min: exposure.duration_min,
                cns_percent,
                otu,
            }
        })
        .collect::<Vec<_>>();
    let total_cns_percent = points.iter().map(|point| point.cns_percent).sum();
    let total_otu = points.iter().map(|point| point.otu).sum();
    let max_oxygen_bar = points
        .iter()
        .map(|point| point.oxygen_bar)
        .fold(0.0, f64::max);

    Some(OxygenToxicityProjection {
        points,
        total_cns_percent,
        total_otu,
        max_oxygen_bar,
        otu_limit: OTU_ONE_DAY_LIMIT,
        dose_exceeded: total_cns_percent > 100.0 || total_otu > OTU_ONE_DAY_LIMIT,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::settings::RebreatherMode;

    const EPSILON: f64 = 0.000_01;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= EPSILON,
            "expected {expected}, got {actual}"
        );
    }

    fn exposure(event_index: usize, oxygen_bar: f64, duration_min: Option<f64>) -> RuntimeExposure {
        RuntimeExposure {
            event_index,
            event_kind: RuntimeEventKind::ConstantDepthSegment,
            mode: RebreatherMode::Oc,
            gas_id: "gas".into(),
            diluent_gas_id: None,
            setpoint_bar: None,
            configured_setpoint_bar: None,
            diluent_oxygen_bar: None,
            shallow_diluent_fallback_active: false,
            hyperoxic_diluent_intercepted: false,
            setpoint_profile: Vec::new(),
            exposure_depth_meter: 6.0,
            duration_min,
            ambient_pressure_bar: 1.6,
            inspired_pressure_bar: 1.5,
            oxygen_bar,
            start_oxygen_bar: oxygen_bar,
            end_oxygen_bar: oxygen_bar,
            min_oxygen_bar: oxygen_bar,
            nitrogen_bar: 0.0,
            helium_bar: 0.0,
        }
    }

    #[test]
    fn cns_matches_reference_table_and_interpolation_behavior() {
        assert_close(cns_percent_for_exposure(1.6, 45.0), 100.0);
        assert_close(cns_percent_for_exposure(1.5, 60.0), 50.0);
        assert_close(cns_percent_for_exposure(0.85, 180.0), 44.444_444);
        assert_close(cns_percent_for_exposure(0.65, 64.5), 10.0);
        assert_close(cns_percent_for_exposure(0.55, 79.5), 10.0);
        assert_close(cns_percent_for_exposure(1.25, 97.5), 50.0);
        assert_close(cns_percent_for_exposure(1.7, 16.875), 100.0);
        assert_close(cns_percent_for_exposure(1.8, 6.328_125), 100.0);
        assert_eq!(cns_percent_for_exposure(0.5, 90.0), 0.0);
        assert_eq!(cns_percent_for_exposure(1.6, 0.0), 0.0);
    }

    #[test]
    fn linear_ramp_integrals_match_analytical_solutions() {
        // Flat ramp matches constant
        assert_close(
            cns_percent_for_linear_exposure(1.4, 1.4, 30.0),
            cns_percent_for_exposure(1.4, 30.0),
        );
        assert_close(
            otu_for_linear_exposure(1.4, 1.4, 30.0),
            otu_for_exposure(1.4, 30.0),
        );

        // OTU linear ramp: 0.5 -> 1.5 bar over 60 min
        // Analytical: (3/11) * (60 / 1.0) * ((1.0 / 0.5)^(11/6) - 0) = (180/11) * 2^(11/6) ~= 58.31337
        assert_close(otu_for_linear_exposure(0.5, 1.5, 60.0), 58.313_37);
        // Symmetry
        assert_close(otu_for_linear_exposure(1.5, 0.5, 60.0), 58.313_37);

        // Sub-0.5 truncation
        assert_close(otu_for_linear_exposure(0.0, 1.5, 90.0), 58.313_37);

        // CNS linear ramp within single table interval: 1.0 -> 1.1 over 10 min
        // L(1.0) = 300, L(1.1) = 240. Integral = 100 * 10 * ln(300/240) / (300 - 240) = 1000 * ln(1.25) / 60
        let expected_cns = (1000.0 * (1.25_f64).ln()) / 60.0;
        assert_close(
            cns_percent_for_linear_exposure(1.0, 1.1, 10.0),
            expected_cns,
        );
    }

    #[test]
    fn otu_matches_reference_values() {
        for (oxygen_bar, expected) in [
            (0.55, 0.146_779_926),
            (0.6, 0.261_532_097),
            (0.8, 0.653_320_133),
            (1.0, 1.0),
            (1.2, 1.323_647_13),
            (1.4, 1.632_031_05),
            (1.6, 1.929_092_33),
            (2.0, 2.498_049_53),
        ] {
            assert_close(otu_for_exposure(oxygen_bar, 1.0), expected);
        }

        assert_close(otu_for_exposure(1.6, 45.0), 86.808_999);
        assert_eq!(otu_for_exposure(0.5, 90.0), 0.0);
    }

    #[test]
    fn projection_preserves_rows_and_sums_dose() {
        let projection = build_oxygen_toxicity_projection(&[
            exposure(0, 1.6, Some(45.0)),
            exposure(1, 1.0, Some(30.0)),
            exposure(2, 1.6, None),
        ])
        .expect("projection");

        assert_eq!(projection.points.len(), 3);
        assert_eq!(projection.points[2].cns_percent, 0.0);
        assert_close(projection.total_cns_percent, 110.0);
        assert_close(projection.total_otu, 116.808_999);
        assert_eq!(projection.max_oxygen_bar, 1.6);
        assert_eq!(projection.otu_limit, 850.0);
        assert!(projection.dose_exceeded);
        assert!(build_oxygen_toxicity_projection(&[]).is_none());
    }
}
