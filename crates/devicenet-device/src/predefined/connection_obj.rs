//! Predefined Connection Object (`0x05`) instance attribute dispatch
//! (`DeviceNet` Vol. 3 Ed. 1.16 §3-8, CIP Vol. 1 Ed. 3.37 §3-4).

#[cfg(any(feature = "cos", feature = "cyclic"))]
use super::endpoint::Instance2Owner;
use super::endpoint::{AckSuppression, IoEndpoint, ServerClass, WatchdogArm};
use super::{MAX_BIT_STROBE_INPUT_BYTES, PredefinedSet, read_fixed};
use devicenet_core::objects::{
    ExplicitConnectionView, ExplicitConnectionWrite, parse_explicit_connection_set,
    read_explicit_connection_attr, write_value as emit,
};
use devicenet_core::protocol::{
    ConnectionState, WatchdogTimeoutAction, attr, can_id, class_id, conn_status, connection, epath,
    service,
};
use devicenet_core::{
    CanId, CipError, ExplicitError, IoAssemblyPair, IoMapping, MacId, ObjectDictionary, ObjectPath,
    Request,
};

const _: () = {
    assert!(can_id::MAX_DLC == 8, "DeviceNet CAN MAX_DLC must be 8");
    assert!(
        class_id::ACK_HANDLER <= u8::MAX as u16,
        "Ack Handler class ID must fit in 8-bit logical segment"
    );
};

const ACK_HANDLER_PATH: [u8; 4] = [
    epath::LOGICAL_CLASS_8,
    class_id::ACK_HANDLER.to_le_bytes()[0],
    epath::LOGICAL_INSTANCE_8,
    1,
];

#[derive(Clone, Copy)]
enum AttrService {
    Get,
    Set,
}

impl AttrService {
    const fn from_code(svc: u8) -> Result<Self, CipError> {
        match svc {
            service::GET_ATTRIBUTE_SINGLE => Ok(Self::Get),
            service::SET_ATTRIBUTE_SINGLE => Ok(Self::Set),
            _ => Err(CipError::ServiceNotSupported),
        }
    }
}

impl<const IO_CAP: usize> PredefinedSet<IO_CAP> {
    pub(crate) fn dispatch<D: ObjectDictionary>(
        &mut self,
        mac: MacId,
        exp_cap: u16,
        req: Request<'_>,
        out: &mut [u8],
        now: u64,
        dict: &mut D,
    ) -> Result<usize, ExplicitError> {
        if req.path.instance == connection::INSTANCE_EXPLICIT {
            return Ok(self.dispatch_explicit_instance(mac, exp_cap, req, out, now)?);
        }
        if !self.instance_present(req.path.instance) {
            return Err(CipError::ObjectDoesNotExist.into());
        }
        let mapping = self
            .effective_mapping(req.path.instance)
            .ok_or(CipError::ObjectDoesNotExist)?;
        let op = AttrService::from_code(req.service)?;
        let attr = req.path.attribute.ok_or(CipError::NotEnoughData)?;
        match op {
            AttrService::Get => {
                if !req.data.is_empty() {
                    return Err(CipError::TooMuchData.into());
                }
                Ok(self.get_io_attr(req.path.instance, mapping, mac, attr, out)?)
            }
            AttrService::Set => self.set_io_attr(req, mapping, attr, out, now, dict),
        }
    }

    fn dispatch_explicit_instance(
        &mut self,
        mac: MacId,
        exp_cap: u16,
        req: Request<'_>,
        out: &mut [u8],
        now: u64,
    ) -> Result<usize, CipError> {
        if !self.explicit_available() {
            return Err(CipError::ObjectDoesNotExist);
        }
        match AttrService::from_code(req.service)? {
            AttrService::Get => {
                let view = ExplicitConnectionView {
                    state: self.explicit.state,
                    produced_id: can_id::Group2Message::ExplicitResponse.can_id(mac),
                    consumed_id: can_id::Group2Message::ExplicitRequest.can_id(mac),
                    initial_comm_char: connection::INIT_COMM_GROUP2,
                    produced_size: exp_cap,
                    consumed_size: exp_cap,
                    expected_packet_rate: self.explicit.rate,
                    timeout_action: self.explicit.action,
                };
                read_explicit_connection_attr(&view, req, out)
            }
            AttrService::Set => {
                let (written, change) = parse_explicit_connection_set(req, out)?;
                match change {
                    ExplicitConnectionWrite::ExpectedPacketRate(rate) => {
                        self.explicit.rate = rate;
                        // A local or UCMM write is not a Receive_Data event
                        // for this port (Vol. 1 tables 3-4.25 and 3-4.28).
                        self.explicit.arm(now, WatchdogArm::Refresh);
                    }
                    ExplicitConnectionWrite::WatchdogTimeoutAction(action) => {
                        self.explicit.action = action;
                    }
                }
                Ok(written)
            }
        }
    }

    fn get_io_attr(
        &self,
        instance: u16,
        mapping: IoMapping,
        mac: MacId,
        attr: u16,
        out: &mut [u8],
    ) -> Result<usize, CipError> {
        let endpoint = self
            .endpoint_ref(instance)
            .ok_or(CipError::ObjectDoesNotExist)?;
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let inst2_ack = match self.instance2.owner {
            Some(Instance2Owner::EventCompanion { ack }) => ack,
            _ => AckSuppression::Acknowledged,
        };
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let inst2_ack = AckSuppression::Acknowledged;
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let inst4_ack = self.producer_ack;
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let inst4_ack = AckSuppression::Acknowledged;

        match attr {
            attr::connection::STATE => emit(out, &[endpoint.connection.state.as_u8()]),
            attr::connection::INSTANCE_TYPE => emit(out, &[connection::TYPE_IO]),
            attr::connection::TRANSPORT_CLASS_TRIGGER => emit(out, &[endpoint.trigger]),
            attr::connection::PRODUCED_CONN_ID => {
                let id = produced_io_can_id(instance, mac, inst2_ack)?;
                emit(out, &id.to_le_bytes())
            }
            attr::connection::CONSUMED_CONN_ID => {
                let id = self.consumed_io_can_id(instance, mac, endpoint.consumed_id, inst4_ack)?;
                emit(out, &id.to_le_bytes())
            }
            attr::connection::INITIAL_COMM_CHAR => emit(
                out,
                &[match instance {
                    connection::INSTANCE_POLL if inst2_ack.is_suppressed() => {
                        connection::INIT_COMM_GROUP2_CONSUME_ONLY
                    }
                    connection::INSTANCE_BIT_STROBE => connection::INIT_COMM_BIT_STROBE,
                    connection::INSTANCE_COS_CYCLIC if inst4_ack.is_suppressed() => {
                        connection::INIT_COMM_GROUP1_PRODUCE_ONLY
                    }
                    _ => connection::INIT_COMM_PREDEF_IO,
                }],
            ),
            attr::connection::PRODUCED_CONN_SIZE => {
                let size = mapping
                    .produced
                    .map_or(0u16, devicenet_core::AssemblyEndpoint::size);
                emit(out, &size.to_le_bytes())
            }
            attr::connection::CONSUMED_CONN_SIZE => {
                let size = if instance == connection::INSTANCE_BIT_STROBE {
                    MAX_BIT_STROBE_INPUT_BYTES
                } else {
                    mapping
                        .consumed
                        .map_or(0u16, devicenet_core::AssemblyEndpoint::size)
                };
                emit(out, &size.to_le_bytes())
            }
            attr::connection::EXPECTED_PACKET_RATE => {
                emit(out, &endpoint.connection.rate.to_le_bytes())
            }
            attr::connection::WATCHDOG_TIMEOUT_ACTION => {
                emit(out, &[endpoint.connection.action.as_u8()])
            }
            attr::connection::PRODUCED_CONN_PATH_LEN
            | attr::connection::PRODUCED_CONN_PATH
            | attr::connection::CONSUMED_CONN_PATH_LEN
            | attr::connection::CONSUMED_CONN_PATH => {
                Self::get_io_path_attr(instance, mapping, attr, inst4_ack, out)
            }
            attr::connection::PRODUCED_INHIBIT_TIME => emit(out, &endpoint.pit.to_le_bytes()),
            _ => Err(CipError::AttributeNotSupported),
        }
    }

    fn consumed_io_can_id(
        &self,
        instance: u16,
        mac: MacId,
        multicast_consumed_id: Option<CanId>,
        inst4_ack: AckSuppression,
    ) -> Result<u16, CipError> {
        let id = match instance {
            connection::INSTANCE_POLL => can_id::Group2Message::IoCommand.can_id(mac).raw(),
            connection::INSTANCE_BIT_STROBE => {
                let owner = self.owner.ok_or(CipError::ObjectStateConflict)?;
                can_id::Group2Message::BitStrobeCommand.can_id(owner).raw()
            }
            connection::INSTANCE_COS_CYCLIC if inst4_ack.is_suppressed() => can_id::UNASSIGNED,
            connection::INSTANCE_COS_CYCLIC => {
                can_id::Group2Message::CosCyclicAck.can_id(mac).raw()
            }
            connection::INSTANCE_MULTICAST_POLL => {
                multicast_consumed_id.map_or(can_id::UNASSIGNED, CanId::raw)
            }
            _ => return Err(CipError::ObjectDoesNotExist),
        };
        Ok(id)
    }

    fn get_io_path_attr(
        instance: u16,
        mapping: IoMapping,
        attr: u16,
        inst4_ack: AckSuppression,
        out: &mut [u8],
    ) -> Result<usize, CipError> {
        let mut buf = [0u8; can_id::MAX_DLC];
        let is_produced = matches!(
            attr,
            attr::connection::PRODUCED_CONN_PATH_LEN | attr::connection::PRODUCED_CONN_PATH
        );
        let is_path_body = matches!(
            attr,
            attr::connection::PRODUCED_CONN_PATH | attr::connection::CONSUMED_CONN_PATH
        );
        let endpoint = if is_produced {
            mapping.produced
        } else {
            mapping.consumed
        };
        let path: &[u8] = if !is_produced && instance == connection::INSTANCE_COS_CYCLIC {
            if inst4_ack.is_suppressed() {
                &[]
            } else {
                &ACK_HANDLER_PATH
            }
        } else if let Some(ep) = endpoint {
            let len =
                ObjectPath::attribute(class_id::ASSEMBLY, ep.instance(), attr::assembly::DATA)
                    .encode_packed_epath(&mut buf)?;
            buf.get(..len).ok_or(CipError::ReplyDataTooLarge)?
        } else {
            &[]
        };
        if is_path_body {
            emit(out, path)
        } else {
            let Ok(len) = u16::try_from(path.len()) else {
                return Err(CipError::ReplyDataTooLarge);
            };
            emit(out, &len.to_le_bytes())
        }
    }

    fn set_io_attr<D: ObjectDictionary>(
        &mut self,
        req: Request<'_>,
        mapping: IoMapping,
        attr: u16,
        out: &mut [u8],
        now: u64,
        dict: &mut D,
    ) -> Result<usize, ExplicitError> {
        let instance = req.path.instance;
        let data = req.data;
        #[cfg(any(feature = "cos", feature = "cyclic"))]
        let inst4_suppressed =
            instance == connection::INSTANCE_COS_CYCLIC && self.producer_ack.is_suppressed();
        #[cfg(not(any(feature = "cos", feature = "cyclic")))]
        let inst4_suppressed = false;
        #[cfg(feature = "cyclic")]
        let reject_zero_epr = instance == connection::INSTANCE_COS_CYCLIC
            && self.producer_kind == Some(super::Kind::Cyclic);
        #[cfg(not(feature = "cyclic"))]
        let reject_zero_epr = false;

        let endpoint = self
            .endpoint_mut(instance)
            .ok_or(CipError::ObjectDoesNotExist)?;
        match attr {
            attr::connection::TRANSPORT_CLASS_TRIGGER | attr::connection::PRODUCED_CONN_SIZE => {
                set_io_configuration(endpoint, mapping, attr, data)?;
                Ok(0)
            }
            #[cfg(feature = "multicast-poll")]
            attr::connection::CONSUMED_CONN_ID
                if instance == connection::INSTANCE_MULTICAST_POLL =>
            {
                let raw_id = u16::from_le_bytes(read_fixed(data)?);
                let Some(id) = CanId::new(raw_id) else {
                    return Err(CipError::InvalidAttributeValue.into());
                };
                if !matches!(
                    can_id::parse_group2(id),
                    Some((_, can_id::Group2Message::MulticastPollCommand))
                ) {
                    return Err(CipError::InvalidAttributeValue.into());
                }
                endpoint.consumed_id = Some(id);
                self.multicast_io.reset();
                Ok(0)
            }
            attr::connection::EXPECTED_PACKET_RATE => {
                let rate = u16::from_le_bytes(read_fixed(data)?);
                if rate == 0 && reject_zero_epr {
                    return Err(CipError::InvalidAttributeValue.into());
                }
                #[cfg(feature = "multicast-poll")]
                if instance == connection::INSTANCE_MULTICAST_POLL && endpoint.consumed_id.is_none()
                {
                    return Err(CipError::InvalidAttributeValue
                        .with_additional(conn_status::MULTICAST_NO_CONSUMED_ID));
                }
                if rate != 0 && rate < endpoint.pit {
                    return Err(CipError::InvalidAttributeValue
                        .with_additional(conn_status::PIT_EXCEEDS_EPR));
                }
                let configuring = endpoint.connection.state == ConnectionState::Configuring;
                if configuring {
                    validate_assemblies_for_start(dict, mapping.instances())?;
                }
                let n = emit(out, data)?;
                let arm_mode = if configuring {
                    dict.try_io_connection_opened(mapping.instances())?;
                    endpoint.connection.state = ConnectionState::Established;
                    WatchdogArm::Initial
                } else {
                    WatchdogArm::Refresh
                };
                endpoint.connection.rate = rate;
                if !inst4_suppressed {
                    endpoint.connection.arm(now, arm_mode);
                }
                Ok(n)
            }
            attr::connection::WATCHDOG_TIMEOUT_ACTION => {
                let [raw] = read_fixed(data)?;
                let Some(
                    action @ (WatchdogTimeoutAction::TimedOut
                    | WatchdogTimeoutAction::AutoDelete
                    | WatchdogTimeoutAction::AutoReset),
                ) = WatchdogTimeoutAction::from_u8(raw)
                else {
                    return Err(CipError::InvalidAttributeValue.into());
                };
                endpoint.connection.action = action;
                Ok(0)
            }
            attr::connection::PRODUCED_INHIBIT_TIME => {
                let pit = u16::from_le_bytes(read_fixed(data)?);
                if endpoint.connection.rate != 0 && pit > endpoint.connection.rate {
                    return Err(CipError::InvalidAttributeValue.into());
                }
                let n = emit(out, data)?;
                endpoint.pit = pit;
                Ok(n)
            }
            attr::connection::STATE..=attr::connection::EXPECTED_PACKET_RATE
            | attr::connection::WATCHDOG_TIMEOUT_ACTION..=attr::connection::PRODUCED_INHIBIT_TIME => {
                Err(CipError::AttributeNotSettable.into())
            }
            _ => Err(CipError::AttributeNotSupported.into()),
        }
    }
}

// Vol. 3 table 3-8.10, Vol. 1 §3-4.9. Only Configuring allows these writes.
// The allocation choice fixes the roles of event clients and Class 0 servers.
fn set_io_configuration(
    endpoint: &mut IoEndpoint,
    mapping: IoMapping,
    attr: u16,
    data: &[u8],
) -> Result<(), CipError> {
    if endpoint.connection.state != ConnectionState::Configuring {
        return Err(CipError::ObjectStateConflict);
    }
    if attr == attr::connection::TRANSPORT_CLASS_TRIGGER {
        let configurable = |trigger| {
            matches!(
                ServerClass::from_trigger(trigger),
                Some(ServerClass::Immediate | ServerClass::Application)
            )
        };
        if !configurable(endpoint.trigger) {
            return Err(CipError::AttributeNotSettable);
        }
        let [trigger] = read_fixed(data)?;
        if !configurable(trigger) {
            return Err(CipError::InvalidAttributeValue);
        }
        endpoint.trigger = trigger;
    } else {
        // All mapped Assemblies have fixed layouts. A different size must
        // be selected through the produced path, never by truncating data.
        let size = mapping
            .produced
            .map_or(0, devicenet_core::AssemblyEndpoint::size);
        if u16::from_le_bytes(read_fixed(data)?) != size {
            return Err(CipError::InvalidAttributeValue);
        }
    }
    Ok(())
}

fn validate_assemblies_for_start<D: ObjectDictionary>(
    dict: &D,
    pair: IoAssemblyPair,
) -> Result<(), ExplicitError> {
    if let Err(err) = dict.validate_io_assemblies(pair) {
        if err == CipError::InvalidAttributeValue {
            let produced_failed = pair.produced.is_some()
                && (pair.consumed.is_none()
                    || dict
                        .validate_io_assemblies(IoAssemblyPair::new(pair.produced, None))
                        .is_err());
            let path_attr = if produced_failed {
                attr::connection::PRODUCED_CONN_PATH
            } else {
                attr::connection::CONSUMED_CONN_PATH
            };
            #[expect(
                clippy::cast_possible_truncation,
                reason = "PRODUCED_CONN_PATH (14) and CONSUMED_CONN_PATH (16) fit in u8"
            )]
            return Err(err.with_additional(path_attr as u8));
        }
        return Err(err.into());
    }
    Ok(())
}

const fn produced_io_can_id(
    instance: u16,
    mac: MacId,
    inst2_ack: AckSuppression,
) -> Result<u16, CipError> {
    match instance {
        connection::INSTANCE_POLL if inst2_ack.is_suppressed() => Ok(can_id::UNASSIGNED),
        connection::INSTANCE_POLL => Ok(can_id::Group1Message::Poll.can_id(mac).raw()),
        connection::INSTANCE_BIT_STROBE => Ok(can_id::Group1Message::BitStrobe.can_id(mac).raw()),
        connection::INSTANCE_COS_CYCLIC => Ok(can_id::Group1Message::CosCyclic.can_id(mac).raw()),
        connection::INSTANCE_MULTICAST_POLL => {
            Ok(can_id::Group1Message::MulticastPoll.can_id(mac).raw())
        }
        _ => Err(CipError::ObjectDoesNotExist),
    }
}
