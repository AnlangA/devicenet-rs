//! Opaque-box CAN-wire E2E protocol suite for a Group 2 Only EMFC (`0x27`) device.
//!
//! Covers Feature Inventory #4-#7 across Tiers 1, 2, and 3:
//! - `f04_can_group2`: CAN 11-bit ID groups & Group 2 Only filtering (Vol. 3 §§2-2, 3-5, 3-14, 3-15)
//! - `f05_dup_mac_boi`: Duplicate MAC ID state machine & Bus-Off/BOI (Vol. 3 §§2-3, 5-4.2.3/4; CT31.3)
//! - `f06_explicit_frag`: Explicit messaging, fragmentation & CT31.4 `>0x7F` drop (Vol. 3 §§2-7, 2-9.3; CT31.4)
//! - `f07_predefined_io`: Predefined I/O connections & Poll/selected modes (Vol. 3 §§2-9.2, 3-5.2, 3-8, 3-10..3-13)
//! - `pairwise`: Tier 3 cross-feature protocol interactions across {F4, F5, F6, F7}

#[path = "e2e_emfc_protocol/f04_can_group2.rs"]
mod f04_can_group2;
#[path = "e2e_emfc_protocol/f05_dup_mac_boi.rs"]
mod f05_dup_mac_boi;
#[path = "e2e_emfc_protocol/f06_explicit_frag.rs"]
mod f06_explicit_frag;
#[path = "e2e_emfc_protocol/f07_predefined_io.rs"]
mod f07_predefined_io;
#[path = "e2e_emfc_protocol/harness.rs"]
mod harness;
#[path = "e2e_emfc_protocol/pairwise.rs"]
mod pairwise;
