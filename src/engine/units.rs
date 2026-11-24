use serde::Serialize;

/// Exact international definition of meters per foot (`0.3048 m/ft`).
pub const METERS_PER_FOOT: f64 = 0.3048;
/// Exact international feet per meter (`1 / 0.3048 ft/m`).
pub const FEET_PER_METER: f64 = 1.0 / METERS_PER_FOOT;
/// Pounds per square inch per bar (`14.503773773020923 psi/bar`).
pub const PSI_PER_BAR: f64 = 14.503_773_773_020_923;
/// Bar per pound per square inch (`1 / PSI_PER_BAR`).
pub const BAR_PER_PSI: f64 = 1.0 / PSI_PER_BAR;
/// Exact international avoirdupois kilograms per pound (`0.45359237 kg/lb`).
pub const KG_PER_POUND: f64 = 0.453_592_37;
/// Exact pounds per kilogram (`1 / 0.45359237 lb/kg`).
pub const POUNDS_PER_KILOGRAM: f64 = 1.0 / KG_PER_POUND;
/// Exact cubic feet per liter derived from [`METERS_PER_FOOT`].
pub const CUBIC_FEET_PER_LITER: f64 = 0.001 / (METERS_PER_FOOT * METERS_PER_FOOT * METERS_PER_FOOT);

/// Descriptor documenting the metric base unit contract emitted on [`crate::DivePlanResult`].
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricBaseUnits {
    /// Depth unit (`"meters"`).
    pub depth: &'static str,
    /// Pressure unit (`"bar"`).
    pub pressure: &'static str,
    /// Volume unit (`"liters"`).
    pub volume: &'static str,
    /// Temperature unit (`"celsius"`).
    pub temperature: &'static str,
    /// Time unit (`"minutes"`).
    pub time: &'static str,
}

/// Canonical metric base unit descriptor returned with every calculated dive plan.
pub const METRIC_BASE_UNITS: MetricBaseUnits = MetricBaseUnits {
    depth: "meters",
    pressure: "bar",
    volume: "liters",
    temperature: "celsius",
    time: "minutes",
};

#[cfg(test)]
pub fn feet_to_meters(value: f64) -> f64 {
    value / FEET_PER_METER
}

#[cfg(test)]
pub fn psi_to_bar(value: f64) -> f64 {
    value * BAR_PER_PSI
}

#[cfg(test)]
pub fn fahrenheit_to_celsius(value: f64) -> f64 {
    (value - 32.0) * 5.0 / 9.0
}

#[cfg(test)]
pub fn pounds_to_kg(value: f64) -> f64 {
    value * KG_PER_POUND
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {actual} to be close to {expected}"
        );
    }

    #[test]
    fn converts_imperial_units_to_metric_base_units() {
        assert_close(feet_to_meters(FEET_PER_METER), 1.0);
        assert_close(psi_to_bar(1.0 / BAR_PER_PSI), 1.0);
        assert_close(fahrenheit_to_celsius(32.0), 0.0);
        assert_close(fahrenheit_to_celsius(212.0), 100.0);
        assert_close(pounds_to_kg(1.0), KG_PER_POUND);
    }

    #[test]
    fn describes_metric_base_units() {
        assert_eq!(METRIC_BASE_UNITS.depth, "meters");
        assert_eq!(METRIC_BASE_UNITS.pressure, "bar");
        assert_eq!(METRIC_BASE_UNITS.volume, "liters");
        assert_eq!(METRIC_BASE_UNITS.temperature, "celsius");
        assert_eq!(METRIC_BASE_UNITS.time, "minutes");
    }
}
