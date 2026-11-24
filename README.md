# `c17-core`

Pure-Rust, zero-`unsafe` technical decompression calculation engine powering **Compartment 17**.

`c17-core` implements the **Bühlmann ZH-L16C** decompression algorithm with **Erik Baker Gradient Factors**, independent nitrogen and helium tissue loading across 16 compartments, Haldane constant-depth and Schreiner linear-ramp integration, NOAA/Baker oxygen toxicity tracking (`CNS%` and `OTU`), multi-gas open-circuit (OC) and fixed-setpoint closed-circuit rebreather (CCR) scheduling, parallel CCR open-circuit bailout planning, and isobaric counterdiffusion (ICD) transition screening.

> **SAFETY & MEDICAL DISCLAIMER**
>
> This library is provided for software development, education, and research. Its outputs are **not operationally validated dive guidance** and have not been certified by any diving, military, or medical authority. Decompression sickness, oxygen toxicity, hypoxia, and gas-planning errors can cause permanent injury or death. Always cross-verify decompression plans against independent certified dive computers and established technical diving training.

## Highlights

- **Zero `unsafe` Rust** and minimal dependencies (`serde` and `serde_json` only).
- **Cross-platform & WebAssembly ready**: compiles cleanly to native targets and `wasm32-unknown-unknown`.
- **Strict metric base units**: meters, bar, liters, Celsius, and minutes across all inputs and outputs.
- **Deterministic & auditable**: includes closed-form analytical math benchmarks, golden Trimix/CCR regression fixtures, and 500+ randomized property-based safety invariant tests (zero M-value/GF ceiling violations and zero open-circuit hypoxia leaks).

## Physiological & Mathematical Model

| Component | Implementation |
| :--- | :--- |
| **Algorithm** | Bühlmann ZH-L16C (16 compartments, published N₂ and He half-times, `a`/`b` coefficients) |
| **Conservatism** | Erik Baker Gradient Factors (`GF Low` / `GF High`, linear GF ramp from first stop to surface) |
| **Tissue Integration** | Haldane exponential uptake/elimination at constant depth; Schreiner linear ramp during ascents/descents |
| **Ambient Pressure** | True hydrostatic pressure $P_{\text{amb}} = P_{\text{surf}} + \frac{d \cdot \rho}{10.0}$, with U.S. Standard Atmosphere altitude derivation |
| **Water Vapor** | Configurable alveolar water-vapor pressure (Bühlmann default `0.0567 bar`) |
| **Initial State** | Surface-equilibrated ambient air (`79%` N₂, `0%` He) |
| **Oxygen Toxicity** | Analytical knot-splitting NOAA/Baker `CNS%` (continuous down to `0.5 bar`, log-linear extrapolation above `1.6 bar`) and Clark/Lambertsen `OTU` integrals |
| **Open Circuit (OC)** | Multi-level profiles, automatic travel & deco gas staging, configurable gas-switch delays, hard hypoxia rejection (`< po2_min_bar`), and ICD screening (`ΔfN₂ > 20%`, `ΔpN₂ > 0.50 bar`, Rule of Fifths) |
| **Closed Circuit (CCR)** | Fixed-setpoint loop modeling with shallow raw-diluent fallback, hyperoxic diluent floor interception, parallel OC bailout schedules from maximum depth, and optional surface-equivalent RMV bailout gas consumption |

## Quick Start

Add `c17-core` to your `Cargo.toml`:

```toml
[dependencies]
c17-core = "0.1"
```

Calculate a decompression schedule:

```rust
use c17_core::{
    calculate_plan, default_global_settings, DivePlanRequest, SquareDiveProfileInput,
};

fn main() -> Result<(), c17_core::PlanError> {
    let request = DivePlanRequest {
        configuration: default_global_settings(),
        dive_profile: SquareDiveProfileInput {
            target_depth_meter: 30.0,
            bottom_time_min: 25.0,
            gas_id: "cyl_default_01".to_string(),
            segments: None,
        },
    };

    let result = calculate_plan(request)?;
    println!("Algorithm: {}", result.algorithm);
    println!("Total ascent time: {:.1} min", result.ascent_schedule.total_ascent_time_min);
    for stop in &result.ascent_schedule.decompression_stops {
        println!("  {:.0} m for {} min ({})", stop.depth_meter, stop.duration_min, stop.gas_id);
    }
    Ok(())
}
```

## Validation & Peer Review

`c17-core` ships with:
- **Analytical formula benchmarks** validating Haldane uptake, Schreiner linear ramps, mixed-gas Bühlmann `a`/`b` GF ceilings, and Baker `CNS`/`OTU` linear ramp integrals to `< 1e-9` precision.
- **Regression fixtures** covering no-decompression air, mixed nitrox/oxygen, normoxic Trimix (`60 m`), hypoxic Trimix (`100 m`), and CCR Trimix with open-circuit bailout.
- **Property-based safety invariants** verifying monotonicity, ceiling safety, and open-circuit hypoxia rejection across randomized multi-gas profiles.

Independent full-profile cross-validation fixtures against external reference planners (such as Subsurface, MultiDeco, and Shearwater) are actively welcomed via pull requests using the `c17.external-profile-case.v0` JSON schema emitted by `build_external_profile_case_request`.

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
