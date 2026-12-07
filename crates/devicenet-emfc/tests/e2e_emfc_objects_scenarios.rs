//! Opaque-box CAN-wire E2E test suite for a Group 2 Only EMFC (`0x27`) device.
//!
//! Covers:
//! - Feature #8 (`f08_base_objects`): Base CIP & `DeviceNet` Objects (`0x01..=0x05`, `0x2B`)
//! - Feature #9 (`f09_emfc_objects`): Semiconductor EMFC Objects (`0x30..=0x34`) & Profile `0x27`
//! - Feature #11 (`f11_identity_nv_switches`): Wire Identity, NV Persistence, Switches & App Callbacks
//! - Feature #14 (`tier3_pairwise`, `tier4_scenarios`): Cross-Feature Pairwise & Real-World EMFC Scenarios
//!
//! All tests interact strictly via opaque-box 11-bit CAN frames, simulated millisecond
//! clocks, public `DeviceConfig`/`EmfcDevice` constructors, `NonvolatileStore`,
//! `SemiconductorDevice`, and `bus_off`/`reset` events.

#[path = "e2e_emfc_objects_scenarios/f08_base_objects.rs"]
mod f08_base_objects;
#[path = "e2e_emfc_objects_scenarios/f09_emfc_objects.rs"]
mod f09_emfc_objects;
#[path = "e2e_emfc_objects_scenarios/f11_identity_nv_switches.rs"]
mod f11_identity_nv_switches;
#[path = "e2e_emfc_objects_scenarios/harness.rs"]
mod harness;
#[path = "e2e_emfc_objects_scenarios/tier3_pairwise.rs"]
mod tier3_pairwise;
#[path = "e2e_emfc_objects_scenarios/tier4_scenarios.rs"]
mod tier4_scenarios;
