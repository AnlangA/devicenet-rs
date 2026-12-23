//! Split transport state separating explicit fragment buffers ([`ExplicitPorts`])
//! from connection/protocol state ([`CoreTransport`]) so explicit dispatch borrows both
//! without allocating stack buffers.

use crate::DeviceMode;
#[cfg(all(
    any(feature = "group2-only", feature = "ucmm"),
    feature = "diagnostics"
))]
use crate::diagnostics::DeviceDiagnostics;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::explicit::ExplicitPort;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::predefined::PredefinedSet;
use devicenet_core::protocol::AllocationChoice;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::{ExplicitFragmentEngine, ExplicitRoute, FragmentTimerEvent};
#[cfg(feature = "ucmm")]
use devicenet_core::{UcmmBodyFormats, UcmmResponder};

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExplicitOrigin {
    Predefined,
    #[cfg(feature = "ucmm")]
    Ucmm,
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy)]
pub(crate) struct ExplicitDispatch {
    pub(crate) kind: ExplicitPort,
    pub(crate) response: ExplicitRoute,
    // A self-releasing MSP still needs the original incoming MAC, XID and
    // CAN ID to match ACKs, even on a Group 1 or Group 3 dynamic connection.
    #[cfg(feature = "multiple-service-packet")]
    pub(crate) request: ExplicitRoute,
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
pub(crate) struct ExplicitPortState<const EXP_CAP: usize> {
    pub(crate) engine: ExplicitFragmentEngine<EXP_CAP>,
    // Retain the negotiated body format until the final ACK has left CAN.
    pub(crate) pending_dispatch: Option<ExplicitDispatch>,
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl<const EXP_CAP: usize> ExplicitPortState<EXP_CAP> {
    pub(crate) const fn new() -> Self {
        const {
            crate::assert_exp_cap::<EXP_CAP>();
        }
        Self {
            engine: ExplicitFragmentEngine::new(),
            pending_dispatch: None,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.engine.reset();
        self.pending_dispatch = None;
    }

    pub(crate) fn on_connection_closed(&mut self) {
        self.pending_dispatch = None;
        if self.engine.pending().is_none() {
            self.engine.reset();
        }
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy, Default)]
pub(crate) struct AbortedPorts {
    pub(crate) predefined: bool,
    #[cfg(feature = "ucmm")]
    pub(crate) ucmm: bool,
}

/// Explicit fragment engine slots owned directly by [`crate::Device`], disjoint from
/// [`crate::device::DeviceCore`] so explicit dispatch runs zero-copy in place.
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
pub(crate) enum ExplicitPorts<const EXP_CAP: usize> {
    Local,
    #[cfg(feature = "group2-only")]
    Group2(ExplicitPortState<EXP_CAP>),
    #[cfg(feature = "ucmm")]
    Ucmm {
        predefined: ExplicitPortState<EXP_CAP>,
        ucmm: ExplicitPortState<EXP_CAP>,
    },
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
impl<const EXP_CAP: usize> ExplicitPorts<EXP_CAP> {
    const LOCAL_TEMPLATE: Self = Self::Local;
    #[cfg(feature = "group2-only")]
    const GROUP2_TEMPLATE: Self = Self::Group2(ExplicitPortState::new());
    #[cfg(feature = "ucmm")]
    const UCMM_TEMPLATE: Self = Self::Ucmm {
        predefined: ExplicitPortState::new(),
        ucmm: ExplicitPortState::new(),
    };

    #[inline]
    pub(crate) fn init_mode(&mut self, mode: DeviceMode) {
        match mode {
            DeviceMode::Local => *self = Self::LOCAL_TEMPLATE,
            #[cfg(feature = "group2-only")]
            DeviceMode::Group2Only => *self = Self::GROUP2_TEMPLATE,
            #[cfg(feature = "ucmm")]
            DeviceMode::Ucmm => *self = Self::UCMM_TEMPLATE,
        }
    }

    pub(crate) const fn port(&self, origin: ExplicitOrigin) -> Option<&ExplicitPortState<EXP_CAP>> {
        match (self, origin) {
            #[cfg(feature = "group2-only")]
            (Self::Group2(port), ExplicitOrigin::Predefined) => Some(port),
            #[cfg(feature = "ucmm")]
            (Self::Ucmm { predefined, .. }, ExplicitOrigin::Predefined) => Some(predefined),
            #[cfg(feature = "ucmm")]
            (Self::Ucmm { ucmm, .. }, ExplicitOrigin::Ucmm) => Some(ucmm),
            _ => None,
        }
    }

    pub(crate) const fn port_mut(
        &mut self,
        origin: ExplicitOrigin,
    ) -> Option<&mut ExplicitPortState<EXP_CAP>> {
        match (self, origin) {
            #[cfg(feature = "group2-only")]
            (Self::Group2(port), ExplicitOrigin::Predefined) => Some(port),
            #[cfg(feature = "ucmm")]
            (Self::Ucmm { predefined, .. }, ExplicitOrigin::Predefined) => Some(predefined),
            #[cfg(feature = "ucmm")]
            (Self::Ucmm { ucmm, .. }, ExplicitOrigin::Ucmm) => Some(ucmm),
            _ => None,
        }
    }

    pub(crate) fn reset(&mut self) {
        match self {
            Self::Local => {}
            #[cfg(feature = "group2-only")]
            Self::Group2(port) => port.reset(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm { predefined, ucmm } => {
                predefined.reset();
                ucmm.reset();
            }
        }
    }

    pub(crate) fn on_time(
        &mut self,
        now: u64,
        #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
    ) -> AbortedPorts {
        let mut aborted = AbortedPorts::default();
        match self {
            Self::Local => {
                let _ = now;
            }
            #[cfg(feature = "group2-only")]
            Self::Group2(port) => {
                aborted.predefined = handle_timer_event(
                    port.engine.on_time_checked(now),
                    #[cfg(feature = "diagnostics")]
                    diag,
                );
            }
            #[cfg(feature = "ucmm")]
            Self::Ucmm { predefined, ucmm } => {
                aborted.predefined = handle_timer_event(
                    predefined.engine.on_time_checked(now),
                    #[cfg(feature = "diagnostics")]
                    diag,
                );
                aborted.ucmm = handle_timer_event(
                    ucmm.engine.on_time_checked(now),
                    #[cfg(feature = "diagnostics")]
                    diag,
                );
            }
        }
        aborted
    }

    pub(crate) fn next_deadline(&self) -> Option<u64> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(port) => port.engine.next_deadline(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm { predefined, ucmm } => predefined
                .engine
                .next_deadline()
                .into_iter()
                .chain(ucmm.engine.next_deadline())
                .min(),
        }
    }
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
fn handle_timer_event(
    event: FragmentTimerEvent,
    #[cfg(feature = "diagnostics")] diag: &mut DeviceDiagnostics,
) -> bool {
    match event {
        FragmentTimerEvent::Retried => {
            #[cfg(feature = "diagnostics")]
            diag.inc_explicit_frag_retries();
            false
        }
        FragmentTimerEvent::Aborted => {
            #[cfg(feature = "diagnostics")]
            diag.inc_explicit_frag_errors();
            true
        }
        _ => false,
    }
}

#[cfg(feature = "ucmm")]
pub(crate) struct UcmmState<const IO_CAP: usize> {
    pub(crate) ucmm: UcmmResponder,
    pub(crate) predefined: PredefinedSet<IO_CAP>,
}

#[cfg(feature = "ucmm")]
impl<const IO_CAP: usize> UcmmState<IO_CAP> {
    pub(crate) const fn new() -> Self {
        Self {
            ucmm: UcmmResponder::new(),
            predefined: PredefinedSet::new(),
        }
    }
}

/// Protocol connection state (Predefined Master/Slave + optional UCMM responder),
/// separated from [`ExplicitPorts`].
#[cfg_attr(
    any(
        all(
            feature = "group2-only",
            not(feature = "ucmm"),
            any(feature = "cos", feature = "cyclic")
        ),
        all(
            feature = "ucmm",
            not(feature = "group2-only"),
            any(
                feature = "cos",
                feature = "cyclic",
                feature = "bit-strobe",
                feature = "multicast-poll"
            )
        )
    ),
    expect(
        clippy::large_enum_variant,
        reason = "no_std zero-heap transport stores PredefinedSet inline alongside unit Local mode"
    )
)]
pub(crate) enum CoreTransport<const IO_CAP: usize> {
    Local,
    #[cfg(feature = "group2-only")]
    Group2(PredefinedSet<IO_CAP>),
    #[cfg(feature = "ucmm")]
    Ucmm(UcmmState<IO_CAP>),
}

impl<const IO_CAP: usize> CoreTransport<IO_CAP> {
    const LOCAL_TEMPLATE: Self = Self::Local;
    #[cfg(feature = "group2-only")]
    const GROUP2_TEMPLATE: Self = Self::Group2(PredefinedSet::new());
    #[cfg(feature = "ucmm")]
    const UCMM_TEMPLATE: Self = Self::Ucmm(UcmmState::new());

    #[inline]
    pub(crate) fn init_mode(&mut self, mode: DeviceMode) {
        match mode {
            DeviceMode::Local => *self = Self::LOCAL_TEMPLATE,
            #[cfg(feature = "group2-only")]
            DeviceMode::Group2Only => *self = Self::GROUP2_TEMPLATE,
            #[cfg(feature = "ucmm")]
            DeviceMode::Ucmm => *self = Self::UCMM_TEMPLATE,
        }
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn init_ucmm_formats(&mut self, formats: UcmmBodyFormats) {
        if let Self::Ucmm(u) = self
            && u.ucmm.set_body_formats(formats).is_err()
        {
            debug_assert!(false, "fresh UCMM responder must accept body formats");
        }
    }

    pub(crate) const fn mode(&self) -> DeviceMode {
        match self {
            Self::Local => DeviceMode::Local,
            #[cfg(feature = "group2-only")]
            Self::Group2(_) => DeviceMode::Group2Only,
            #[cfg(feature = "ucmm")]
            Self::Ucmm(_) => DeviceMode::Ucmm,
        }
    }

    pub(crate) const fn has_established_connection(&self) -> bool {
        match self {
            Self::Local => false,
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.has_established_connection(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.ucmm.is_open() || u.predefined.has_established_connection(),
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn port_open(&self, origin: ExplicitOrigin) -> bool {
        match origin {
            ExplicitOrigin::Predefined => self
                .predefined()
                .is_some_and(PredefinedSet::explicit_available),
            #[cfg(feature = "ucmm")]
            ExplicitOrigin::Ucmm => self.dynamic_open(),
        }
    }

    pub(crate) const fn dynamic_open(&self) -> bool {
        match self {
            Self::Local => false,
            #[cfg(feature = "group2-only")]
            Self::Group2(_) => false,
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.ucmm.is_open(),
        }
    }

    pub(crate) const fn has_io_timed_out(&self) -> bool {
        match self {
            Self::Local => false,
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.has_io_timed_out(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.predefined.has_io_timed_out(),
        }
    }

    pub(crate) fn supported_choices(&self) -> AllocationChoice {
        match self {
            Self::Local => AllocationChoice::EMPTY,
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.supported_choices(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.predefined.supported_choices(),
        }
    }

    pub(crate) fn allocation_information(&self) -> [u8; 2] {
        match self {
            Self::Local => [0, devicenet_core::protocol::additional_status::NONE],
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.allocation_information(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.predefined.allocation_information(),
        }
    }

    pub(crate) fn capacity(&self) -> u16 {
        match self {
            Self::Local => 0,
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.capacity_slots(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.predefined.capacity_slots() + 1,
        }
    }

    pub(crate) const fn predefined_instance_present(&self, instance: u16) -> bool {
        match self {
            Self::Local => {
                let _ = instance;
                false
            }
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.instance_present(instance),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.predefined.instance_present(instance),
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) const fn predefined(&self) -> Option<&PredefinedSet<IO_CAP>> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => Some(predefined),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => Some(&u.predefined),
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) const fn predefined_mut(&mut self) -> Option<&mut PredefinedSet<IO_CAP>> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => Some(predefined),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => Some(&mut u.predefined),
        }
    }

    pub(crate) fn reset(&mut self, now: u64) {
        match self {
            Self::Local => {
                let _ = now;
            }
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.reset(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => {
                u.ucmm.close(now);
                u.predefined.reset();
            }
        }
    }

    pub(crate) fn restore_defaults(&mut self) {
        match self {
            Self::Local => {}
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.restore_defaults(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.predefined.restore_defaults(),
        }
    }

    pub(crate) fn on_time(&mut self, now: u64, dict: &mut impl devicenet_core::ObjectDictionary) {
        match self {
            Self::Local => {
                let _ = (now, dict);
            }
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.on_time(now, dict),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => {
                u.predefined.on_time(now, dict);
                if let Some(action) = u.ucmm.expired_action(now) {
                    dict.connection_timed_out(devicenet_core::UCMM_INSTANCE, action);
                }
                let was_open = u.ucmm.is_open();
                u.ucmm
                    .on_time_with_children(now, u.predefined.child_connections());
                if was_open && !u.ucmm.is_open() {
                    u.predefined.dynamic_parent_closed();
                }
            }
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<u64> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(predefined) => predefined.next_deadline(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u
                .ucmm
                .next_deadline()
                .into_iter()
                .chain(u.predefined.next_deadline())
                .min(),
        }
    }
}
