use super::error::PlanError;

const STANDARD_SEA_LEVEL_PRESSURE_BAR: f64 = 1.013_25;
const PRESSURE_ALTITUDE_SCALE_METER: f64 = 44_331.0;
const PRESSURE_ALTITUDE_EXPONENT: f64 = 1.0 / 0.190_263;

/// Minimum supported elevation in meters (`-5,000 m`) for standard-atmosphere conversion.
pub const MIN_STANDARD_ATMOSPHERE_ELEVATION_METER: f64 = -5_000.0;
/// Maximum supported elevation in meters (`11,000 m`, troposphere ceiling) for standard-atmosphere conversion.
pub const MAX_STANDARD_ATMOSPHERE_ELEVATION_METER: f64 = 11_000.0;

/// Calculates standard atmospheric pressure in bar at a given elevation in meters.
///
/// Uses the U.S. Standard Atmosphere barometric formula valid between -5,000 m and 11,000 m.
///
/// # Errors
///
/// Returns [`PlanError`] if `elevation_meter` is non-finite or outside the supported range.
pub fn standard_surface_pressure_bar(elevation_meter: f64) -> Result<f64, PlanError> {
    if !elevation_meter.is_finite()
        || !(MIN_STANDARD_ATMOSPHERE_ELEVATION_METER..=MAX_STANDARD_ATMOSPHERE_ELEVATION_METER)
            .contains(&elevation_meter)
    {
        return Err(PlanError::new(format!(
            "Elevation must be between {MIN_STANDARD_ATMOSPHERE_ELEVATION_METER:.0} and {MAX_STANDARD_ATMOSPHERE_ELEVATION_METER:.0} meters for standard-atmosphere pressure."
        )));
    }

    Ok(STANDARD_SEA_LEVEL_PRESSURE_BAR
        * (1.0 - elevation_meter / PRESSURE_ALTITUDE_SCALE_METER).powf(PRESSURE_ALTITUDE_EXPONENT))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.000_001,
            "expected {actual} to be close to {expected}"
        );
    }

    #[test]
    fn derives_standard_atmosphere_pressure_at_reference_elevations() {
        assert_close(standard_surface_pressure_bar(0.0).unwrap(), 1.013_25);
        assert_close(standard_surface_pressure_bar(1_000.0).unwrap(), 0.898_746);
        assert_close(standard_surface_pressure_bar(3_000.0).unwrap(), 0.701_087);
        assert_close(standard_surface_pressure_bar(5_000.0).unwrap(), 0.540_201);
    }

    #[test]
    fn accepts_the_documented_troposphere_range_boundaries() {
        assert!(standard_surface_pressure_bar(MIN_STANDARD_ATMOSPHERE_ELEVATION_METER).is_ok());
        assert!(standard_surface_pressure_bar(MAX_STANDARD_ATMOSPHERE_ELEVATION_METER).is_ok());
    }

    #[test]
    fn rejects_non_finite_and_out_of_range_elevations() {
        for elevation in [f64::NAN, f64::INFINITY, -5_001.0, 11_001.0] {
            assert!(standard_surface_pressure_bar(elevation).is_err());
        }
    }
}
