//! Per-peer channel, flags, and lifecycle state machine for [`super::Scanner`].

use super::helpers::{is_reconcile_conflict, open_originator, path, source_cooldown_deadline};
use super::types::{PeerConfig, PeerStatus, ScannerError};
use crate::admission::is_competing_open;
use crate::session::{Group2Session, UcmmSession};
use crate::{ClientError, ExplicitExchange, Group2Proxy, LinkState};
use devicenet_core::protocol::{AllocationChoice, attr, class_id, service};
use devicenet_core::{CanFrame, MacId, Node, ReceiveBusy, Request};

const ZERO_MAC: MacId = MacId::new(0).expect("MAC ID 0 is valid");

pub(super) enum PeerChannel<const EXP_CAP: usize, const T: usize> {
    Ucmm {
        link: UcmmSession,
        exchange: ExplicitExchange<EXP_CAP>,
    },
    Group2 {
        link: Group2Session,
        proxy: Option<Group2Proxy<T, EXP_CAP>>,
    },
}

impl<const EXP_CAP: usize, const T: usize> PeerChannel<EXP_CAP, T> {
    const EMPTY_UCMM: Self = Self::Ucmm {
        link: UcmmSession::PLACEHOLDER,
        exchange: ExplicitExchange::new(),
    };

    const EMPTY_GROUP2: Self = Self::Group2 {
        link: Group2Session::PLACEHOLDER,
        proxy: None,
    };

    /// Initialize a UCMM channel directly into `slot` from `.rodata` to avoid large stack temporaries.
    pub(super) fn insert_ucmm(slot: &mut Option<Self>, link: UcmmSession) {
        *slot = const { Some(Self::EMPTY_UCMM) };
        if let Some(Self::Ucmm { link: dst, .. }) = slot.as_mut() {
            *dst = link;
        }
    }

    /// Initialize a Group 2 channel directly into `slot` from `.rodata` to avoid large stack temporaries.
    pub(super) fn insert_group2(
        slot: &mut Option<Self>,
        local: MacId,
        remote: MacId,
        allocation: AllocationChoice,
    ) -> Result<(), ClientError> {
        let link = Group2Session::allocate_set(local, remote, allocation)?;
        *slot = const { Some(Self::EMPTY_GROUP2) };
        if let Some(Self::Group2 { link: dst, .. }) = slot.as_mut() {
            *dst = link;
        }
        Ok(())
    }

    pub(super) fn control_node(&self) -> &dyn Node {
        match self {
            Self::Ucmm { link, .. } => link,
            Self::Group2 { link, .. } => link,
        }
    }

    pub(super) fn control_node_mut(&mut self) -> &mut dyn Node {
        match self {
            Self::Ucmm { link, .. } => link,
            Self::Group2 { link, .. } => link,
        }
    }

    pub(super) fn explicit(&mut self, req: Request<'_>) -> Result<(), ClientError> {
        match self {
            Self::Ucmm { link, .. } => link.explicit(req),
            Self::Group2 { link, .. } => link.explicit(req),
        }
    }

    pub(super) fn take_control_result(&mut self) -> Option<Result<(), ClientError>> {
        match self {
            Self::Ucmm { link, .. } => link.take_result().map(|r| r.map(|_| ())),
            Self::Group2 { link, .. } => link.take_result().map(|r| r.map(|_| ())),
        }
    }

    pub(super) const fn instance(&self) -> u16 {
        match self {
            Self::Group2 { .. } => 1,
            Self::Ucmm { link, .. } => match link.instance() {
                Some(inst) => inst,
                None => 0,
            },
        }
    }

    pub(super) const fn exchange(&self) -> Option<&ExplicitExchange<EXP_CAP>> {
        match self {
            Self::Ucmm { exchange, .. } => Some(exchange),
            Self::Group2 {
                proxy: Some(proxy), ..
            } => Some(proxy.local_exchange()),
            Self::Group2 { proxy: None, .. } => None,
        }
    }

    pub(super) const fn exchange_mut(&mut self) -> Option<&mut ExplicitExchange<EXP_CAP>> {
        match self {
            Self::Ucmm { exchange, .. } => Some(exchange),
            Self::Group2 {
                proxy: Some(proxy), ..
            } => Some(proxy.local_exchange_mut()),
            Self::Group2 { proxy: None, .. } => None,
        }
    }

    pub(super) const fn proxy(&self) -> Option<&Group2Proxy<T, EXP_CAP>> {
        match self {
            Self::Group2 { proxy, .. } => proxy.as_ref(),
            Self::Ucmm { .. } => None,
        }
    }

    pub(super) const fn proxy_mut(&mut self) -> Option<&mut Group2Proxy<T, EXP_CAP>> {
        match self {
            Self::Group2 { proxy, .. } => proxy.as_mut(),
            Self::Ucmm { .. } => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenAttempt {
    First,
    Retry,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AllocateStage {
    Initial,
    AfterReconcile,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Idle,
    Open(OpenAttempt),
    Allocate(AllocateStage),
    SetAttribute,
    Heartbeat,
    Release,
    Close,
    Reconcile,
}

/// Normal control-plane progression outcome (distinguishing clean teardown from faults).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ControlStep {
    Continue,
    Closed,
}

#[derive(Clone, Copy)]
pub(super) struct PeerFlags(u8);

impl PeerFlags {
    pub(super) const USED_SOURCE: u8 = 1 << 0;
    pub(super) const OBSERVED_UCMM: u8 = 1 << 1;
    pub(super) const CONTESTED: u8 = 1 << 2;
    pub(super) const WANT_REMOVE: u8 = 1 << 3;
    pub(super) const APP_ACTIVE: u8 = 1 << 4;

    pub(super) const EMPTY: Self = Self(0);

    pub(super) const fn get(self, mask: u8) -> bool {
        self.0 & mask != 0
    }

    pub(super) const fn set(&mut self, mask: u8) {
        self.0 |= mask;
    }

    pub(super) const fn clear(&mut self, mask: u8) {
        self.0 &= !mask;
    }
}

pub(super) struct Peer<const EXP_CAP: usize, const T: usize> {
    pub(super) mac: MacId,
    pub(super) config: PeerConfig,
    pub(super) status: PeerStatus,
    pub(super) control: Control,
    pub(super) channel: Option<PeerChannel<EXP_CAP, T>>,
    pub(super) epoch: u32,
    pub(super) source: Option<u8>,
    pub(super) flags: PeerFlags,
    pub(super) owned: AllocationChoice,
    pub(super) step: usize,
    pub(super) due: u64,
    pub(super) fault: Option<ClientError>,
    pub(super) pending_error: Option<ClientError>,
}

impl<const EXP_CAP: usize, const T: usize> Peer<EXP_CAP, T> {
    const EMPTY: Self = Self {
        mac: ZERO_MAC,
        config: PeerConfig {
            retry_ms: 0,
            heartbeat_ms: 0,
        },
        status: PeerStatus::Offline,
        control: Control::Idle,
        channel: None,
        epoch: 0,
        source: None,
        flags: PeerFlags::EMPTY,
        owned: AllocationChoice::EMPTY,
        step: 0,
        due: 0,
        fault: None,
        pending_error: None,
    };

    /// Initialize in caller-owned storage. Keeping the template constant avoids
    /// constructing an `EXP_CAP`-byte exchange and `T` proxy workspaces on a runtime stack.
    pub(super) fn insert(slot: &mut Option<Self>, mac: MacId, config: PeerConfig) {
        *slot = const { Some(Self::EMPTY) };
        if let Some(peer) = slot.as_mut() {
            peer.mac = mac;
            peer.config = config;
        }
    }

    fn set_ucmm_channel(&mut self, mut link: UcmmSession, now: u64) {
        link.on_time(now);
        PeerChannel::insert_ucmm(&mut self.channel, link);
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn set_group2_channel(
        &mut self,
        local: MacId,
        allocation: AllocationChoice,
        now: u64,
    ) -> Result<(), ClientError> {
        PeerChannel::insert_group2(&mut self.channel, local, self.mac, allocation)?;
        if let Some(ch) = self.channel.as_mut() {
            ch.control_node_mut().on_time(now);
        }
        self.epoch = self.epoch.wrapping_add(1);
        Ok(())
    }

    fn clear_channel(&mut self) {
        self.channel = None;
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub(super) const fn is_online(&self) -> bool {
        matches!(
            self.status,
            PeerStatus::OnlineGroup2 | PeerStatus::OnlineUcmm
        )
    }

    pub(super) const fn heartbeat_due(&mut self, now: u64) {
        self.due = now.saturating_add(self.config.heartbeat_ms as u64);
    }

    pub(super) const fn has_pending_response(&self) -> bool {
        self.pending_error.is_some()
            || match self.channel.as_ref() {
                Some(ch) => match ch.exchange() {
                    Some(ex) => ex.has_result(),
                    None => false,
                },
                None => false,
            }
    }

    pub(super) fn start_app_explicit(
        &mut self,
        request: Request<'_>,
        now: u64,
    ) -> Result<(), ScannerError> {
        if !self.is_online() || self.flags.get(PeerFlags::WANT_REMOVE) {
            return Err(ScannerError::Offline);
        }
        if self.control != Control::Idle
            || self.flags.get(PeerFlags::APP_ACTIVE)
            || self.has_pending_response()
        {
            return Err(ScannerError::Busy);
        }
        let result = match self.channel.as_mut() {
            Some(PeerChannel::Group2 {
                link,
                proxy: Some(proxy),
            }) => link
                .reserve_route()
                .and_then(|r| proxy.start_local_explicit(r, request, now)),
            Some(PeerChannel::Ucmm { link, exchange }) => link
                .reserve_route()
                .and_then(|r| exchange.start(r, request)),
            _ => Err(ClientError::NotConnected),
        };
        result.map_err(ScannerError::from)?;
        if let Some(PeerChannel::Ucmm { exchange, .. }) = self.channel.as_mut() {
            exchange.on_time(now);
        }
        self.flags.set(PeerFlags::APP_ACTIVE);
        Ok(())
    }

    pub(super) fn take_response(&mut self, out: &mut [u8]) -> Result<Option<usize>, ScannerError> {
        if let Some(err) = self.pending_error.take() {
            return Err(ScannerError::Protocol(err));
        }
        let Some(exchange) = self.channel.as_mut().and_then(PeerChannel::exchange_mut) else {
            return Ok(None);
        };
        match exchange.take_response(out) {
            Err(ClientError::BufferTooSmall { required }) => {
                Err(ScannerError::BufferTooSmall { required })
            }
            other => other.map_err(ScannerError::Protocol),
        }
    }

    pub(super) fn begin_discovery(
        &mut self,
        local: MacId,
        source: Option<u8>,
        now: u64,
    ) -> Result<(), ClientError> {
        let node = open_originator(local, self.mac, source)?;
        self.source = source;
        self.flags.clear(PeerFlags::USED_SOURCE);
        self.flags.clear(PeerFlags::OBSERVED_UCMM);
        self.flags.clear(PeerFlags::CONTESTED);
        self.set_ucmm_channel(node, now);
        self.status = PeerStatus::Discovering;
        self.control = Control::Open(OpenAttempt::First);
        Ok(())
    }

    pub(super) fn switch_open_group(
        &mut self,
        local: MacId,
        next_source: Option<u8>,
        now: u64,
    ) -> Result<(), ClientError> {
        let node = open_originator(local, self.mac, next_source)?;
        self.source = next_source;
        self.flags.set(PeerFlags::OBSERVED_UCMM);
        self.set_ucmm_channel(node, now);
        self.control = Control::Open(OpenAttempt::First);
        Ok(())
    }

    pub(super) fn finish_configuration(
        &mut self,
        local: MacId,
        now: u64,
    ) -> Result<(), ClientError> {
        self.status = match self.channel.as_mut().ok_or(ClientError::NotConnected)? {
            PeerChannel::Group2 { link, proxy } => {
                Group2Proxy::insert(proxy, local, self.mac, link.format(), now)?;
                PeerStatus::OnlineGroup2
            }
            PeerChannel::Ucmm { .. } => PeerStatus::OnlineUcmm,
        };
        self.fault = None;
        self.heartbeat_due(now);
        Ok(())
    }

    fn handle_open_result(
        &mut self,
        local: MacId,
        now: u64,
        attempt: OpenAttempt,
        choice: AllocationChoice,
        result: Result<(), ClientError>,
    ) -> Result<ControlStep, ClientError> {
        if result == Err(ClientError::Timeout) {
            if attempt == OpenAttempt::First {
                let node = open_originator(local, self.mac, self.source)?;
                self.set_ucmm_channel(node, now);
                self.control = Control::Open(OpenAttempt::Retry);
                return Ok(ControlStep::Continue);
            }
            if self.flags.get(PeerFlags::OBSERVED_UCMM) {
                return Err(ClientError::Timeout);
            }
            if self.flags.get(PeerFlags::CONTESTED) {
                return Err(ClientError::Busy);
            }
            // Only two unanswered UCMM Opens permit access to this unconnected port (§3-15.1).
            self.source = None;
            self.set_group2_channel(local, AllocationChoice::EXPLICIT.union(choice), now)?;
            self.control = Control::Allocate(AllocateStage::Initial);
            self.status = PeerStatus::Allocating;
            return Ok(ControlStep::Continue);
        }
        result?;
        self.flags.set(PeerFlags::USED_SOURCE);
        if choice.is_empty() {
            self.status = PeerStatus::Configuring;
            self.step = 0;
        } else {
            self.channel
                .as_mut()
                .ok_or(ClientError::NotConnected)?
                .explicit(Request {
                    service: service::ALLOCATE_MASTER_SLAVE,
                    path: path(class_id::DEVICENET, 1, None),
                    data: &[choice.bits(), local.get()],
                })?;
            self.control = Control::Allocate(AllocateStage::Initial);
            self.status = PeerStatus::Allocating;
        }
        Ok(ControlStep::Continue)
    }

    fn handle_reconcile_result(
        &mut self,
        local: MacId,
        now: u64,
        choice: AllocationChoice,
    ) -> Result<ControlStep, ClientError> {
        self.owned = AllocationChoice::EMPTY;
        if self.flags.get(PeerFlags::WANT_REMOVE) {
            if let Some(PeerChannel::Ucmm { link, .. }) = self.channel.as_mut() {
                link.close()?;
                self.control = Control::Close;
                return Ok(ControlStep::Continue);
            }
            return Ok(ControlStep::Closed);
        }
        match self.channel.as_mut() {
            Some(PeerChannel::Group2 { .. }) => {
                self.set_group2_channel(local, AllocationChoice::EXPLICIT.union(choice), now)?;
                self.control = Control::Allocate(AllocateStage::AfterReconcile);
                self.status = PeerStatus::Allocating;
            }
            Some(PeerChannel::Ucmm { link, .. }) if !choice.is_empty() => {
                link.explicit(Request {
                    service: service::ALLOCATE_MASTER_SLAVE,
                    path: path(class_id::DEVICENET, 1, None),
                    data: &[choice.bits(), local.get()],
                })?;
                self.control = Control::Allocate(AllocateStage::AfterReconcile);
                self.status = PeerStatus::Allocating;
            }
            Some(PeerChannel::Ucmm { link, .. }) => {
                link.close()?;
                self.control = Control::Close;
            }
            None => return Err(ClientError::NotConnected),
        }
        Ok(ControlStep::Continue)
    }

    pub(super) fn handle_control_result(
        &mut self,
        local: MacId,
        now: u64,
        op: Control,
        choice: AllocationChoice,
        result: Result<(), ClientError>,
    ) -> Result<ControlStep, ClientError> {
        self.control = Control::Idle;
        if let Control::Open(attempt) = op {
            return self.handle_open_result(local, now, attempt, choice, result);
        }
        if op == Control::Allocate(AllocateStage::Initial) && is_reconcile_conflict(result) {
            // §3-5.2: previous allocation to this same allocator survived a lost response.
            match self.channel.as_mut().ok_or(ClientError::NotConnected)? {
                PeerChannel::Group2 { link, .. } => link.release()?,
                PeerChannel::Ucmm { link, .. } => link.explicit(Request {
                    service: service::RELEASE_MASTER_SLAVE,
                    path: path(class_id::DEVICENET, 1, None),
                    data: &[choice.bits()],
                })?,
            }
            self.control = Control::Reconcile;
            return Ok(ControlStep::Continue);
        }
        result?;
        match op {
            Control::Allocate(_) => {
                self.owned = if matches!(self.channel, Some(PeerChannel::Group2 { .. })) {
                    choice.union(AllocationChoice::EXPLICIT)
                } else {
                    choice
                };
                self.status = PeerStatus::Configuring;
                self.step = 0;
            }
            Control::SetAttribute => self.step += 1,
            Control::Heartbeat => {
                self.heartbeat_due(now);
                if let Some(proxy) = self.channel.as_mut().and_then(PeerChannel::proxy_mut) {
                    proxy.end_local_transaction();
                }
            }
            Control::Reconcile => return self.handle_reconcile_result(local, now, choice),
            Control::Release => {
                self.owned = AllocationChoice::EMPTY;
                if let Some(PeerChannel::Ucmm { link, .. }) = self.channel.as_mut() {
                    link.close()?;
                    self.control = Control::Close;
                } else {
                    return Ok(ControlStep::Closed);
                }
            }
            Control::Close => return Ok(ControlStep::Closed),
            Control::Idle | Control::Open(_) => {}
        }
        Ok(ControlStep::Continue)
    }

    /// Cleanly finalize a completed Release/Close teardown without recording a synthetic fault.
    pub(super) fn finish_close(&mut self, now: u64) -> Option<(u8, u64)> {
        let retired = if let Some(id) = self.source.take()
            && self.flags.get(PeerFlags::USED_SOURCE)
        {
            Some((id, source_cooldown_deadline(now, self.config.heartbeat_ms)))
        } else {
            None
        };
        self.flags.clear(PeerFlags::USED_SOURCE);
        self.flags.clear(PeerFlags::APP_ACTIVE);
        self.clear_channel();
        self.owned = AllocationChoice::EMPTY;
        self.control = Control::Idle;
        if !self.flags.get(PeerFlags::WANT_REMOVE) {
            self.status = PeerStatus::Recovering;
            self.due = now.saturating_add(u64::from(self.config.retry_ms));
        }
        retired
    }

    pub(super) fn poll_app_completion(&mut self, now: u64) -> Result<(), ClientError> {
        if self.flags.get(PeerFlags::APP_ACTIVE)
            && self
                .channel
                .as_ref()
                .and_then(PeerChannel::exchange)
                .is_some_and(ExplicitExchange::has_result)
        {
            self.flags.clear(PeerFlags::APP_ACTIVE);
            if let Some(proxy) = self.channel.as_mut().and_then(PeerChannel::proxy_mut) {
                proxy.end_local_transaction();
            }
            if let Some(error) = self
                .channel
                .as_ref()
                .and_then(PeerChannel::exchange)
                .and_then(ExplicitExchange::transport_failure)
            {
                return Err(error);
            }
            self.heartbeat_due(now);
        }
        if self
            .channel
            .as_ref()
            .and_then(PeerChannel::proxy)
            .is_some_and(Group2Proxy::is_downstream_uncertain)
        {
            return Err(ClientError::Timeout);
        }
        Ok(())
    }

    pub(super) fn begin_remove_teardown(&mut self) -> Result<bool, ClientError> {
        let Some(channel) = &mut self.channel else {
            return Ok(false);
        };
        if channel.proxy().is_some_and(Group2Proxy::is_downstream_busy) {
            return Ok(false);
        }
        self.control = match channel {
            PeerChannel::Group2 { link, proxy } => {
                *proxy = None;
                link.release()?;
                Control::Release
            }
            PeerChannel::Ucmm { link, .. } if !self.owned.is_empty() => {
                link.explicit(Request {
                    service: service::RELEASE_MASTER_SLAVE,
                    path: path(class_id::DEVICENET, 1, None),
                    data: &[self.owned.bits()],
                })?;
                Control::Release
            }
            PeerChannel::Ucmm { link, .. } => {
                link.close()?;
                Control::Close
            }
        };
        Ok(true)
    }

    pub(super) fn send_config_attr(
        &mut self,
        instance: u16,
        attribute: u16,
        value: u16,
    ) -> Result<(), ClientError> {
        self.channel
            .as_mut()
            .ok_or(ClientError::NotConnected)?
            .explicit(Request {
                service: service::SET_ATTRIBUTE_SINGLE,
                path: path(class_id::CONNECTION, instance, Some(attribute)),
                data: &value.to_le_bytes(),
            })?;
        self.control = Control::SetAttribute;
        Ok(())
    }

    pub(super) fn send_heartbeat(&mut self) -> Result<(), ClientError> {
        if let Some(proxy) = self.channel.as_mut().and_then(PeerChannel::proxy_mut)
            && proxy.begin_local_transaction().is_err()
        {
            return Ok(());
        }
        self.channel
            .as_mut()
            .ok_or(ClientError::NotConnected)?
            .explicit(Request {
                service: service::GET_ATTRIBUTE_SINGLE,
                path: path(class_id::IDENTITY, 1, Some(attr::identity::VENDOR_ID)),
                data: &[],
            })?;
        self.control = Control::Heartbeat;
        Ok(())
    }

    /// Enter recovery, returning `(source_id, cooldown_deadline)` if a used source ID was retired.
    pub(super) fn enter_recovery(
        &mut self,
        link_state: LinkState,
        now: u64,
        error: ClientError,
    ) -> Option<(u8, u64)> {
        if self.flags.get(PeerFlags::APP_ACTIVE)
            && !self
                .channel
                .as_ref()
                .and_then(PeerChannel::exchange)
                .is_some_and(ExplicitExchange::has_result)
        {
            self.pending_error = Some(error);
            if let Some(exchange) = self.channel.as_mut().and_then(PeerChannel::exchange_mut) {
                exchange.abort(error);
            }
        }
        let first_failure = self.status != PeerStatus::Recovering;
        if first_failure || self.fault.is_none() {
            self.fault = Some(error);
        }
        if let Some(PeerChannel::Group2 { proxy, .. }) = &mut self.channel {
            *proxy = None;
        }
        self.flags.clear(PeerFlags::APP_ACTIVE);
        self.control = Control::Idle;
        self.status = PeerStatus::Recovering;
        self.due = now.saturating_add(u64::from(self.config.retry_ms));
        if link_state == LinkState::Online
            && first_failure
            && !self.flags.get(PeerFlags::WANT_REMOVE)
        {
            // An accepted Open may reveal unsupported parameters. Release the
            // actual remote instance, including after later configuration fails.
            match self.channel.as_mut() {
                Some(PeerChannel::Ucmm { link, .. }) if link.instance().is_some() => {
                    self.flags.set(PeerFlags::USED_SOURCE);
                    if !self.owned.is_empty()
                        && link
                            .explicit(Request {
                                service: service::RELEASE_MASTER_SLAVE,
                                path: path(class_id::DEVICENET, 1, None),
                                data: &[self.owned.bits()],
                            })
                            .is_ok()
                    {
                        self.control = Control::Release;
                        return None;
                    }
                    if link.close().is_ok() {
                        self.control = Control::Close;
                        return None;
                    }
                }
                Some(PeerChannel::Group2 { link, .. }) if !self.owned.is_empty() => {
                    if link.release().is_ok() {
                        self.control = Control::Release;
                        return None;
                    }
                }
                _ => {}
            }
        }
        let retired = if let Some(id) = self.source.take()
            && self.flags.get(PeerFlags::USED_SOURCE)
        {
            Some((id, source_cooldown_deadline(now, self.config.heartbeat_ms)))
        } else {
            None
        };
        self.flags.clear(PeerFlags::USED_SOURCE);
        self.clear_channel();
        self.owned = AllocationChoice::EMPTY;
        retired
    }

    pub(super) fn on_frame(&mut self, local: MacId, frame: &CanFrame) -> Result<(), ReceiveBusy> {
        if matches!(self.control, Control::Open(_)) && is_competing_open(local, self.mac, frame) {
            // §3-15.4.2: competing controller with a lower MAC takes precedence.
            self.flags.set(PeerFlags::CONTESTED);
        }
        match &mut self.channel {
            Some(PeerChannel::Ucmm { link, exchange }) => {
                exchange.on_frame(frame)?;
                link.on_frame(frame)?;
            }
            Some(PeerChannel::Group2 { link, proxy }) => {
                if let Some(proxy) = proxy {
                    proxy.on_frame(frame)?;
                }
                link.on_frame(frame)?;
            }
            None => {}
        }
        Ok(())
    }

    pub(super) fn on_time(&mut self, now: u64) {
        match &mut self.channel {
            Some(PeerChannel::Ucmm { link, exchange }) => {
                exchange.on_time(now);
                link.on_time(now);
            }
            Some(PeerChannel::Group2 { link, proxy }) => {
                if let Some(proxy) = proxy {
                    proxy.on_time(now);
                }
                link.on_time(now);
            }
            None => {}
        }
    }

    pub(super) fn next_deadline(&self) -> Option<u64> {
        let due = match self.status {
            PeerStatus::OnlineGroup2 | PeerStatus::OnlineUcmm
                if self.control == Control::Idle
                    && !self.flags.get(PeerFlags::WANT_REMOVE)
                    && !self.flags.get(PeerFlags::APP_ACTIVE)
                    && !self
                        .channel
                        .as_ref()
                        .and_then(PeerChannel::proxy)
                        .is_some_and(Group2Proxy::is_downstream_busy) =>
            {
                Some(self.due)
            }
            PeerStatus::Offline | PeerStatus::Recovering
                if self.control == Control::Idle && !self.flags.get(PeerFlags::WANT_REMOVE) =>
            {
                Some(self.due)
            }
            _ => None,
        };
        let (ex_dl, proxy_dl, link_dl) = match &self.channel {
            Some(PeerChannel::Ucmm { link, exchange }) => {
                (exchange.next_deadline(), None, link.next_deadline())
            }
            Some(PeerChannel::Group2 { link, proxy }) => (
                None,
                proxy.as_ref().and_then(Node::next_deadline),
                link.next_deadline(),
            ),
            None => (None, None, None),
        };
        due.into_iter()
            .chain(ex_dl)
            .chain(proxy_dl)
            .chain(link_dl)
            .min()
    }
}
