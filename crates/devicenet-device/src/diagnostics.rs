//! Lightweight saturating diagnostic counters for [`crate::Device`].

/// Lightweight saturating diagnostic counters tracking CAN framing, silent drops,
/// fragmentation events, and bus-off occurrences on a [`crate::Device`].
///
/// Counters saturate at [`u32::MAX`], persist across [`crate::Device::reset`] and
/// [`crate::Device::bus_off`], and are cleared only by [`crate::Device::reset_diagnostics`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct DeviceDiagnostics {
    /// Total CAN frames passed to [`crate::Device::on_frame`].
    pub rx_frames: u32,
    /// Total CAN frames confirmed transmitted via [`crate::Device::complete_tx`] or
    /// [`crate::Device::tx_result`] with [`crate::TxOutcome::Sent`].
    pub tx_frames: u32,
    /// Incoming frames rejected with [`crate::ReceiveBusy`] due to pending transmit backpressure.
    pub rx_busy_drops: u32,
    /// Explicit requests silently dropped because the CIP service code had bit `7` set (`> 0x7F`).
    pub silent_drop_invalid_service: u32,
    /// Active I/O frames silently dropped because of malformed length or framing.
    pub silent_drop_io_malformed: u32,
    /// Non-Duplicate-MAC frames silently dropped while not in [`crate::NetworkState::Online`].
    pub silent_drop_inactive_state: u32,
    /// Explicit fragmentation errors (malformed, out-of-sequence, overflow, rejected, or aborted).
    pub explicit_frag_errors: u32,
    /// Explicit fragment ACK-timeout retransmissions queued by the fragmentation engine.
    pub explicit_frag_retries: u32,
    /// Unacknowledged I/O fragment reassembly errors (empty, malformed, out-of-sequence, or overflow).
    pub io_frag_errors: u32,
    /// Total CAN bus-off events reported via [`crate::Device::bus_off`].
    pub bus_off_events: u32,
}

impl DeviceDiagnostics {
    /// All diagnostic counters initialized to zero.
    pub const ZERO: Self = Self {
        rx_frames: 0,
        tx_frames: 0,
        rx_busy_drops: 0,
        silent_drop_invalid_service: 0,
        silent_drop_io_malformed: 0,
        silent_drop_inactive_state: 0,
        explicit_frag_errors: 0,
        explicit_frag_retries: 0,
        io_frag_errors: 0,
        bus_off_events: 0,
    };

    #[inline]
    pub(crate) const fn inc_rx_frames(&mut self) {
        self.rx_frames = self.rx_frames.saturating_add(1);
    }

    #[inline]
    pub(crate) const fn inc_tx_frames(&mut self) {
        self.tx_frames = self.tx_frames.saturating_add(1);
    }

    #[inline]
    pub(crate) const fn inc_rx_busy_drops(&mut self) {
        self.rx_busy_drops = self.rx_busy_drops.saturating_add(1);
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    #[inline]
    pub(crate) const fn inc_silent_drop_invalid_service(&mut self) {
        self.silent_drop_invalid_service = self.silent_drop_invalid_service.saturating_add(1);
    }

    #[cfg(all(
        any(feature = "group2-only", feature = "ucmm"),
        any(
            feature = "poll",
            feature = "bit-strobe",
            feature = "multicast-poll",
            feature = "cos",
            feature = "cyclic"
        )
    ))]
    #[inline]
    pub(crate) const fn inc_silent_drop_io_malformed(&mut self) {
        self.silent_drop_io_malformed = self.silent_drop_io_malformed.saturating_add(1);
    }

    #[inline]
    pub(crate) const fn inc_silent_drop_inactive_state(&mut self) {
        self.silent_drop_inactive_state = self.silent_drop_inactive_state.saturating_add(1);
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    #[inline]
    pub(crate) const fn inc_explicit_frag_errors(&mut self) {
        self.explicit_frag_errors = self.explicit_frag_errors.saturating_add(1);
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    #[inline]
    pub(crate) const fn inc_explicit_frag_retries(&mut self) {
        self.explicit_frag_retries = self.explicit_frag_retries.saturating_add(1);
    }

    #[cfg(all(
        any(feature = "group2-only", feature = "ucmm"),
        any(
            feature = "poll",
            feature = "multicast-poll",
            feature = "cos",
            feature = "cyclic"
        )
    ))]
    #[inline]
    pub(crate) const fn inc_io_frag_errors(&mut self) {
        self.io_frag_errors = self.io_frag_errors.saturating_add(1);
    }

    #[inline]
    pub(crate) const fn inc_bus_off_events(&mut self) {
        self.bus_off_events = self.bus_off_events.saturating_add(1);
    }
}
