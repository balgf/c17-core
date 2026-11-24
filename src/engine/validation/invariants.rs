//! Invariant property-based tests verifying safety, physiological boundaries,
//! and numerical robustness of the decompression engine across randomized profiles.

use super::super::algorithm::buhlmann;
use super::super::ceiling::tissue_ceiling;
use super::super::gas::InspiredInertGasPressures;
use super::super::planner::{calculate_plan, DivePlanRequest, SquareDiveProfileInput};
use super::super::settings::{default_global_settings, GasRackEntry, RebreatherMode};
use super::super::test_support::{
    ean32_travel_gas, ean50_bailout_gas, ean50_deco_gas, oxygen_bailout_gas, oxygen_deco_gas,
    trimix_18_45_bailout_gas, trimix_18_45_bottom_gas, trimix_21_35_travel_gas,
};
use super::super::tissue::{
    surface_equilibrium, update_linear_depth, TissueCompartment, TissueState,
};

/// Deterministic, zero-dependency pseudorandom number generator for reproducible property tests.
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    fn gen_range_f64(&mut self, min: f64, max: f64) -> f64 {
        min + self.next_f64() * (max - min)
    }

    fn gen_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }
}

fn standard_gas_rack() -> Vec<GasRackEntry> {
    vec![
        trimix_18_45_bottom_gas(),
        trimix_21_35_travel_gas(),
        ean32_travel_gas(),
        ean50_deco_gas(),
        oxygen_deco_gas(),
    ]
}

#[test]
fn randomized_profiles_never_violate_gf_ceiling_or_hypoxia_invariants() {
    let mut rng = SplitMix64::new(0xC17_D1FE_CAFE_BEEF);
    let mut tested_profiles = 0;

    for _ in 0..500 {
        let depth_meter = (rng.gen_range_f64(12.0, 60.0) / 3.0).round() * 3.0;
        let bottom_time_min = rng.gen_range_f64(10.0, 50.0).round();
        let gf_low = (rng.gen_range_f64(0.20, 0.70) * 100.0).round() / 100.0;
        let gf_high = (rng.gen_range_f64(gf_low, 0.90) * 100.0).round() / 100.0;

        let mut config = default_global_settings();
        config.conservatism.gf_low = gf_low;
        config.conservatism.gf_high = gf_high;
        config.gas_rack = standard_gas_rack();

        let is_ccr = rng.gen_bool();
        if is_ccr {
            config.rebreather_setup.mode = RebreatherMode::Ccr;
            config.rebreather_setup.ccr_options.default_setpoint_bar =
                (rng.gen_range_f64(0.9, 1.4) * 10.0).round() / 10.0;
            config.gas_rack.extend([
                trimix_18_45_bailout_gas(),
                ean50_bailout_gas(),
                oxygen_bailout_gas(),
            ]);
            config.planner_setup.bailout_rmv_liter_per_min = Some(30.0);
        }

        let request = DivePlanRequest {
            configuration: config.clone(),
            dive_profile: SquareDiveProfileInput {
                target_depth_meter: depth_meter,
                bottom_time_min,
                gas_id: "cyl_tx18_45".to_string(),
                segments: None,
            },
        };

        let result = match calculate_plan(request) {
            Ok(res) => res,
            Err(_) => continue,
        };

        tested_profiles += 1;

        // INVARIANT 1: Zero M-value ceiling violations during ascent, and zero surface GF_high ceiling violations
        let env = &config.environment;

        for snapshot in &result.tissue_snapshots {
            let amb_p = super::super::gas::ambient_pressure_bar(
                snapshot.depth_meter,
                env.surface_pressure_bar,
                env.water_density_kg_l,
            );

            // Never violate raw Buhlmann M-value ceiling at any point during ascent:
            for c in &snapshot.compartments {
                let comp = TissueCompartment {
                    nitrogen_bar: c.nitrogen_bar,
                    helium_bar: c.helium_bar,
                };
                let raw_tol = super::super::ceiling::raw_tolerated_ambient_pressure_bar(
                    comp,
                    c.compartment_number - 1,
                );
                assert!(
                    amb_p >= raw_tol - 1e-6,
                    "Raw Buhlmann M-value ceiling violation: Diver at {:.2}m (amb P={:.3} bar), compartment {} tolerated P={:.3} bar",
                    snapshot.depth_meter,
                    amb_p,
                    c.compartment_number,
                    raw_tol,
                );
            }
        }

        // Final snapshot upon surfacing must completely satisfy GF_high ceiling at surface:
        let final_snapshot = result.tissue_snapshots.last().expect("final snapshot");
        assert_eq!(final_snapshot.depth_meter, 0.0);
        let mut final_comps = [TissueCompartment {
            nitrogen_bar: 0.0,
            helium_bar: 0.0,
        }; 16];
        for (i, c) in final_snapshot.compartments.iter().enumerate() {
            final_comps[i] = TissueCompartment {
                nitrogen_bar: c.nitrogen_bar,
                helium_bar: c.helium_bar,
            };
        }
        let surface_ceiling = tissue_ceiling(
            &TissueState {
                compartments: final_comps,
            },
            env.surface_pressure_bar,
            env.water_density_kg_l,
            gf_high,
        );
        assert!(
            surface_ceiling.depth_meter <= 1e-4,
            "Surface GF_high violation: Surfaced with ceiling depth {:.2}m",
            surface_ceiling.depth_meter,
        );

        // INVARIANT 2: Zero open-circuit hypoxia leaks
        if matches!(config.rebreather_setup.mode, RebreatherMode::Oc) {
            for exposure in &result.runtime_exposures {
                if exposure.duration_min.unwrap_or(0.0) > 0.0 {
                    assert!(
                        exposure.min_oxygen_bar + 1e-6 >= config.gas_thresholds.po2_min_bar,
                        "Open-circuit hypoxia leak: Gas '{}' reaches pO2 {:.3} bar < limit {:.2} bar at depth {:.1}m",
                        exposure.gas_id,
                        exposure.min_oxygen_bar,
                        config.gas_thresholds.po2_min_bar,
                        exposure.exposure_depth_meter,
                    );
                }
            }
        }

        // Also verify bailout track hypoxia invariant:
        if let Some(bailout) = &result.bailout_plan {
            for exposure in &bailout.runtime_exposures {
                if exposure.duration_min.unwrap_or(0.0) > 0.0 {
                    assert!(
                        exposure.min_oxygen_bar + 1e-6 >= config.gas_thresholds.po2_min_bar,
                        "Bailout hypoxia leak: Gas '{}' reaches pO2 {:.3} bar < limit {:.2} bar",
                        exposure.gas_id,
                        exposure.min_oxygen_bar,
                        config.gas_thresholds.po2_min_bar,
                    );
                }
            }
        }
    }

    assert!(
        tested_profiles >= 400,
        "Expected at least 400 valid random profiles tested, got {tested_profiles}"
    );
}

#[test]
fn decompression_stop_time_is_strictly_monotonic_with_respect_to_bottom_time() {
    let mut rng = SplitMix64::new(0x1234_5678_9ABC_DEF0);

    for _ in 0..50 {
        let depth_meter = (rng.gen_range_f64(30.0, 55.0) / 3.0).round() * 3.0;
        let mut config = default_global_settings();
        config.gas_rack = standard_gas_rack();

        let mut previous_stop_time = 0;

        for step in 0..5 {
            let bottom_time_min = 20.0 + (step as f64) * 8.0;
            let request = DivePlanRequest {
                configuration: config.clone(),
                dive_profile: SquareDiveProfileInput {
                    target_depth_meter: depth_meter,
                    bottom_time_min,
                    gas_id: "cyl_tx18_45".to_string(),
                    segments: None,
                },
            };

            let result = calculate_plan(request).expect("monotonicity profile should calculate");
            let current_stop_time = result.ascent_schedule.total_decompression_stop_time_min;

            assert!(
                current_stop_time >= previous_stop_time,
                "Monotonicity violation at {:.0}m: bottom time {:.0}m gave {} min stops, but earlier gave {} min",
                depth_meter,
                bottom_time_min,
                current_stop_time,
                previous_stop_time
            );

            previous_stop_time = current_stop_time;
        }
    }
}

#[test]
fn schreiner_linear_descent_satisfies_temporal_and_depth_additivity() {
    let mut rng = SplitMix64::new(0xFEED_FACE_CAFE_BEEF);

    for _ in 0..30 {
        let d0 = 0.0;
        let d1 = rng.gen_range_f64(15.0, 35.0);
        let d2 = rng.gen_range_f64(45.0, 75.0);
        let rate_m_per_min = rng.gen_range_f64(15.0, 25.0);

        let t1 = (d1 - d0) / rate_m_per_min;
        let t2 = (d2 - d1) / rate_m_per_min;
        let total_t = (d2 - d0) / rate_m_per_min;

        let surface_p = 1.013;
        let density = 1.03;
        let vapor_p = 0.0567;
        let f_n2 = 0.40;
        let f_he = 0.45;

        let make_insp = |depth: f64| {
            let amb = surface_p + (depth * density) / 10.0;
            let insp = (amb - vapor_p).max(0.0);
            InspiredInertGasPressures {
                ambient_pressure_bar: amb,
                inspired_pressure_bar: insp,
                nitrogen_bar: insp * f_n2,
                helium_bar: insp * f_he,
            }
        };

        let p_start = make_insp(d0);
        let p_mid = make_insp(d1);
        let p_end = make_insp(d2);

        let initial_tissues = surface_equilibrium(p_start);

        // 1-step descent from d0 directly to d2:
        let single_step_tissues = update_linear_depth(initial_tissues, p_start, p_end, total_t);

        // 2-step descent from d0 to d1, then d1 to d2:
        let mid_tissues = update_linear_depth(initial_tissues, p_start, p_mid, t1);
        let two_step_tissues = update_linear_depth(mid_tissues, p_mid, p_end, t2);

        for i in 0..buhlmann::COMPARTMENT_COUNT {
            let diff_n2 = (single_step_tissues.compartments[i].nitrogen_bar
                - two_step_tissues.compartments[i].nitrogen_bar)
                .abs();
            let diff_he = (single_step_tissues.compartments[i].helium_bar
                - two_step_tissues.compartments[i].helium_bar)
                .abs();

            assert!(
                diff_n2 < 1e-9,
                "Schreiner additivity N2 mismatch in compartment {i}: diff={diff_n2}"
            );
            assert!(
                diff_he < 1e-9,
                "Schreiner additivity He mismatch in compartment {i}: diff={diff_he}"
            );
        }
    }
}
