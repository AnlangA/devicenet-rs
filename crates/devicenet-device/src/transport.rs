use crate::DeviceMode;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::predefined::PredefinedSet;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use devicenet_core::ExplicitFragmentEngine;
#[cfg(feature = "ucmm")]
use devicenet_core::UcmmResponder;

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
#[derive(Clone, Copy)]
pub(crate) struct ReplyRoute {
    pub(crate) id: u16,
    pub(crate) header: u8,
}

#[cfg(any(feature = "group2-only", feature = "ucmm"))]
pub(crate) struct ExplicitPortState<const EXP_CAP: usize> {
    pub(crate) engine: ExplicitFragmentEngine<EXP_CAP>,
    pub(crate) pending_dispatch: Option<ReplyRoute>,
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
        if !self.engine.transmitting() && self.engine.pending().is_none() {
            self.engine.reset();
        }
    }
}

#[cfg(feature = "group2-only")]
pub(crate) struct Group2Transport<const EXP_CAP: usize, const IO_CAP: usize> {
    pub(crate) predefined: PredefinedSet<IO_CAP>,
    pub(crate) port: ExplicitPortState<EXP_CAP>,
}

#[cfg(feature = "group2-only")]
impl<const EXP_CAP: usize, const IO_CAP: usize> Group2Transport<EXP_CAP, IO_CAP> {
    pub(crate) const fn new() -> Self {
        Self {
            predefined: PredefinedSet::new(),
            port: ExplicitPortState::new(),
        }
    }
}

#[cfg(feature = "ucmm")]
pub(crate) struct UcmmTransport<const EXP_CAP: usize, const IO_CAP: usize> {
    pub(crate) ucmm: UcmmResponder,
    pub(crate) predefined: PredefinedSet<IO_CAP>,
    pub(crate) predefined_port: ExplicitPortState<EXP_CAP>,
    pub(crate) ucmm_port: ExplicitPortState<EXP_CAP>,
}

#[cfg(feature = "ucmm")]
impl<const EXP_CAP: usize, const IO_CAP: usize> UcmmTransport<EXP_CAP, IO_CAP> {
    pub(crate) const fn new() -> Self {
        Self {
            ucmm: UcmmResponder::new(),
            predefined: PredefinedSet::new(),
            predefined_port: ExplicitPortState::new(),
            ucmm_port: ExplicitPortState::new(),
        }
    }
}

#[allow(
    clippy::large_enum_variant,
    reason = "no_std fixed-capacity transport avoids heap allocation; variant size delta depends on compiled features and target pointer width"
)]
pub(crate) enum Transport<const EXP_CAP: usize, const IO_CAP: usize> {
    Local,
    #[cfg(feature = "group2-only")]
    Group2(Group2Transport<EXP_CAP, IO_CAP>),
    #[cfg(feature = "ucmm")]
    Ucmm(UcmmTransport<EXP_CAP, IO_CAP>),
}

impl<const EXP_CAP: usize, const IO_CAP: usize> Transport<EXP_CAP, IO_CAP> {
    #[inline]
    pub(crate) const fn empty(mode: DeviceMode) -> Self {
        match mode {
            DeviceMode::Local => Self::Local,
            #[cfg(feature = "group2-only")]
            DeviceMode::Group2Only => Self::Group2(const { Group2Transport::new() }),
            #[cfg(feature = "ucmm")]
            DeviceMode::Ucmm => Self::Ucmm(const { UcmmTransport::new() }),
        }
    }

    pub(crate) fn mode(&self) -> DeviceMode {
        match self {
            Self::Local => DeviceMode::Local,
            #[cfg(feature = "group2-only")]
            Self::Group2(_) => DeviceMode::Group2Only,
            #[cfg(feature = "ucmm")]
            Self::Ucmm(_) => DeviceMode::Ucmm,
        }
    }

    pub(crate) fn has_established_connection(&self) -> bool {
        match self {
            Self::Local => false,
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => g.predefined.has_established_connection(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.ucmm.is_open() || u.predefined.has_established_connection(),
        }
    }

    pub(crate) fn has_io_timed_out(&self) -> bool {
        match self {
            Self::Local => false,
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => g.predefined.has_io_timed_out(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u.predefined.has_io_timed_out(),
        }
    }

    pub(crate) fn connection_instance_stats(&self) -> (u16, u16) {
        match self {
            Self::Local => (0, 0),
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => g.predefined.instance_stats(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => {
                let (mut max_id, mut count) = u.predefined.instance_stats();
                if u.ucmm.is_open() {
                    max_id = max_id.max(devicenet_core::UCMM_INSTANCE);
                    count += 1;
                }
                (max_id, count)
            }
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn predefined(&self) -> Option<&PredefinedSet<IO_CAP>> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => Some(&g.predefined),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => Some(&u.predefined),
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn predefined_mut(&mut self) -> Option<&mut PredefinedSet<IO_CAP>> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => Some(&mut g.predefined),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => Some(&mut u.predefined),
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn predefined_port(&self) -> Option<&ExplicitPortState<EXP_CAP>> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => Some(&g.port),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => Some(&u.predefined_port),
        }
    }

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    pub(crate) fn predefined_port_mut(&mut self) -> Option<&mut ExplicitPortState<EXP_CAP>> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => Some(&mut g.port),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => Some(&mut u.predefined_port),
        }
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn ucmm_port(&self) -> Option<&ExplicitPortState<EXP_CAP>> {
        match self {
            Self::Ucmm(u) => Some(&u.ucmm_port),
            _ => None,
        }
    }

    #[cfg(feature = "ucmm")]
    pub(crate) fn ucmm_port_mut(&mut self) -> Option<&mut ExplicitPortState<EXP_CAP>> {
        match self {
            Self::Ucmm(u) => Some(&mut u.ucmm_port),
            _ => None,
        }
    }

    pub(crate) fn reset(&mut self, now: u64) {
        match self {
            Self::Local => {
                let _ = now;
            }
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => {
                g.predefined.reset();
                g.port.reset();
            }
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => {
                u.ucmm.close(now);
                u.predefined.reset();
                u.predefined_port.reset();
                u.ucmm_port.reset();
            }
        }
    }

    pub(crate) fn on_time(&mut self, now: u64) {
        match self {
            Self::Local => {
                let _ = now;
            }
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => {
                g.predefined.on_time(now);
                if !g.predefined.explicit_available() {
                    g.port.on_connection_closed();
                }
                g.port.engine.on_time(now);
            }
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => {
                let was_open = u.ucmm.is_open();
                u.ucmm.on_time(now);
                if was_open && !u.ucmm.is_open() {
                    u.ucmm_port.on_connection_closed();
                    u.predefined.dynamic_parent_closed();
                }
                u.predefined.on_time(now);
                if !u.predefined.explicit_available() {
                    u.predefined_port.on_connection_closed();
                }
                u.predefined_port.engine.on_time(now);
                u.ucmm_port.engine.on_time(now);
            }
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<u64> {
        match self {
            Self::Local => None,
            #[cfg(feature = "group2-only")]
            Self::Group2(g) => g
                .predefined
                .next_deadline()
                .into_iter()
                .chain(g.port.engine.next_deadline())
                .min(),
            #[cfg(feature = "ucmm")]
            Self::Ucmm(u) => u
                .ucmm
                .next_deadline()
                .into_iter()
                .chain(u.predefined.next_deadline())
                .chain(u.predefined_port.engine.next_deadline())
                .chain(u.ucmm_port.engine.next_deadline())
                .min(),
        }
    }
}
