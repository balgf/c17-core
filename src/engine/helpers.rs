use super::ceiling::tissue_ceiling;
use super::gas::ambient_pressure_bar;
use super::settings::EnvironmentSettings;
use super::tissue::TissueState;

const CEILING_TOLERANCE_BAR: f64 = 1e-9;
const DEFAULT_ASCENT_STEP_METER: f64 = 3.0;

pub fn segment_duration_min(depth_delta_meter: f64, rate_meter_per_min: f64) -> f64 {
    if depth_delta_meter == 0.0 {
        return 0.0;
    }

    depth_delta_meter / rate_meter_per_min
}

pub fn configured_ascent_step_meter(stop_interval_meter: f64) -> f64 {
    if stop_interval_meter.is_finite() && stop_interval_meter > 0.0 {
        stop_interval_meter
    } else {
        DEFAULT_ASCENT_STEP_METER
    }
}

pub fn tissues_allow_depth(
    tissues: &TissueState,
    depth_meter: f64,
    gradient_factor: f64,
    environment: &EnvironmentSettings,
) -> bool {
    let ceiling = tissue_ceiling(
        tissues,
        environment.surface_pressure_bar,
        environment.water_density_kg_l,
        gradient_factor,
    );
    let ambient_pressure_bar = ambient_pressure_bar(
        depth_meter,
        environment.surface_pressure_bar,
        environment.water_density_kg_l,
    );

    ceiling.tolerated_ambient_pressure_bar <= ambient_pressure_bar + CEILING_TOLERANCE_BAR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascent_step_uses_positive_finite_configuration() {
        assert_eq!(configured_ascent_step_meter(6.0), 6.0);
        assert_eq!(configured_ascent_step_meter(0.0), 3.0);
        assert_eq!(configured_ascent_step_meter(f64::NAN), 3.0);
    }

    #[test]
    fn zero_depth_delta_has_zero_duration() {
        assert_eq!(segment_duration_min(0.0, 9.0), 0.0);
        assert_eq!(segment_duration_min(18.0, 9.0), 2.0);
    }
}
