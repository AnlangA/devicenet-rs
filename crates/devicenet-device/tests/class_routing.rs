//! Cross-check the built-in CIP class registry through the public `Device` API.

use devicenet_core::protocol::{attr, class_id};
use devicenet_core::{CipError, ExplicitError, MacId, ObjectDictionary, ObjectPath, Request};
use devicenet_device::{Device, DeviceConfig, DeviceMode, Identity, SwitchConfig};

#[path = "support/settings.rs"]
mod settings;

/// Deliberately overclaim every path. A standard service reaching us is a routing bug.
#[derive(Default)]
struct Extension {
    #[cfg(all(feature = "group2-only", feature = "poll"))]
    closed: u8,
}

impl ObjectDictionary for Extension {
    fn for_each_class_id(&self, visit: &mut dyn FnMut(u16)) {
        // A custom dictionary cannot advertise a disabled built-in class.
        visit(class_id::ACK_HANDLER);
    }

    #[cfg(all(feature = "group2-only", feature = "poll"))]
    fn io_connection_closed(&mut self, _: devicenet_core::IoAssemblyPair) {
        self.closed += 1;
    }

    fn claims_extension(&self, _: ObjectPath, _: u8) -> bool {
        true
    }

    fn dispatch(&mut self, request: Request<'_>, _: &mut [u8]) -> Result<usize, ExplicitError> {
        if request.path.attribute == Some(100) {
            Ok(0)
        } else {
            Err(CipError::ResourceUnavailable.into())
        }
    }
}

fn device(mode: DeviceMode) -> Device<Extension, settings::Store> {
    let identity = Identity {
        vendor_id: 1,
        device_type: 2,
        product_code: 3,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 4,
    };
    Device::new(
        DeviceConfig::new(MacId::new(2).expect("valid MAC"), identity)
            .with_mode(mode)
            .with_switches(SwitchConfig::from_rotary_switches(99, 0)),
        Extension::default(),
    )
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn local_reset_and_mac_change_each_close_the_poll_binding_once() {
    // Vol. 1 Ed. 3.37 §5A-2.4.1 and Vol. 3 Ed. 1.16 §5-4.2.1.
    // Both operations already clear I/O bindings during the device transition.
    use devicenet_core::{AssemblyEndpoint, CanFrame, IoMapping, TxOutcome, protocol::service};

    for action in [
        Request::service(service::RESET, class_id::IDENTITY, 1, &[]),
        Request::set_attribute(class_id::DEVICENET, 1, attr::devicenet::MAC_ID, &[7]),
    ] {
        let mut dev = device(DeviceMode::Group2Only);
        dev.bind_storage(settings::Store::default()).unwrap();
        dev.configure_poll(IoMapping::new(AssemblyEndpoint::new(8, 1), None))
            .unwrap();
        for time in [1_000, 2_000] {
            dev.tx_result(TxOutcome::Sent);
            dev.on_time(time);
        }
        dev.on_frame(&CanFrame::from_raw(0x416, &[1, 0x4b, 3, 1, 3, 1]).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), [1, 0xcb, 0]);
        dev.tx_result(TxOutcome::Sent);
        let epr = Request::set_attribute(
            class_id::CONNECTION,
            2,
            attr::connection::EXPECTED_PACKET_RATE,
            &[0, 0],
        );
        assert_eq!(dev.dispatch(epr, &mut [0; 2]), Ok(2));
        assert_eq!(dev.dictionary().closed, 0);
        assert_eq!(dev.dispatch(action, &mut []), Ok(0));
        assert_eq!(dev.dictionary().closed, 1);
    }
}

fn class_attribute(dev: &mut Device<Extension, settings::Store>, class: u16, id: u16) -> u16 {
    let mut value = [0; 2];
    assert_eq!(
        dev.dispatch(Request::get_attribute(class, 0, id), &mut value),
        Ok(2),
        "class 0x{class:02x} attribute {id} should return a UINT"
    );
    u16::from_le_bytes(value)
}

#[test]
fn every_advertised_class_protects_standard_metadata_and_accepts_extensions() {
    // CIP Vol. 1 Ed. 3.37 §4-4.1, §5A-3.2. Check all compiled modes in the same build.
    let modes = [
        DeviceMode::Local,
        #[cfg(feature = "group2-only")]
        DeviceMode::Group2Only,
        #[cfg(feature = "ucmm")]
        DeviceMode::Ucmm,
    ];
    for mode in modes {
        let mut dev = device(mode);
        let mut list = [0; 12];
        let get = Request::get_attribute(
            class_id::MESSAGE_ROUTER,
            1,
            attr::message_router::OBJECT_LIST,
        );
        let len = dev.dispatch(get, &mut list).unwrap();
        let has_ack = mode != DeviceMode::Local && cfg!(any(feature = "cos", feature = "cyclic"));
        assert_eq!(mode.has_ack_handler(), has_ack);
        let expected: &[u16] = if has_ack {
            &[1, 2, 3, 5, 0x2b]
        } else {
            &[1, 2, 3, 5]
        };
        assert_eq!(len, 2 + 2 * expected.len());
        assert_eq!(
            usize::from(u16::from_le_bytes([list[0], list[1]])),
            expected.len()
        );
        for (pair, &class) in list[2..len].as_chunks::<2>().0.iter().zip(expected) {
            assert_eq!(u16::from_le_bytes(*pair), class);
            let revision = if class == class_id::DEVICENET { 2 } else { 1 };
            assert_eq!(
                class_attribute(&mut dev, class, attr::CLASS_REVISION),
                revision
            );
            for id in [attr::CLASS_MAX_INSTANCE, attr::CLASS_NUM_INSTANCES] {
                assert_eq!(
                    class_attribute(&mut dev, class, id),
                    u16::from(class != class_id::CONNECTION)
                );
            }
            let set = Request::set_attribute(class, 0, attr::CLASS_REVISION, &[1, 0]);
            assert_eq!(
                dev.dispatch(set, &mut []),
                Err(CipError::ServiceNotSupported.into())
            );
            assert_eq!(
                dev.dispatch(Request::get_attribute(class, 0, 100), &mut []),
                Ok(0)
            );
        }
        if has_ack {
            // Vol. 1 Table 5A-31.3. An ACK timer write echoes the period.
            let timer = attr::ack_handler::ACK_TIMER;
            let mut reply = [0; 2];
            let set = Request::set_attribute(class_id::ACK_HANDLER, 1, timer, &[37, 0]);
            assert_eq!(dev.dispatch(set, &mut reply), Ok(2));
            assert_eq!(reply, [37, 0]);
            reply.fill(0);
            let get = Request::get_attribute(class_id::ACK_HANDLER, 1, timer);
            assert_eq!(dev.dispatch(get, &mut reply), Ok(2));
            assert_eq!(reply, [37, 0]);
            assert_eq!(
                dev.dispatch(
                    Request::get_attribute(class_id::ACK_HANDLER, 2, timer),
                    &mut reply
                ),
                Err(CipError::ObjectDoesNotExist.into())
            );
        } else {
            for instance in [0, 1] {
                for attribute in [1, 100] {
                    let req = Request::get_attribute(class_id::ACK_HANDLER, instance, attribute);
                    assert_eq!(
                        dev.dispatch(req, &mut []),
                        Err(CipError::PathDestinationUnknown.into())
                    );
                }
            }
        }
    }
}

#[cfg(all(feature = "group2-only", feature = "poll"))]
#[test]
fn connection_counts_and_vendor_attributes_follow_sparse_live_instances() {
    // DeviceNet Vol. 3 Ed. 1.16 §§3-5, 3-8, 3-11. Established Poll survives
    // release of its explicit parent, leaving a hole below Max Instance.
    use devicenet_core::{AssemblyEndpoint, CanFrame, IoMapping, TxOutcome};

    fn check(dev: &mut Device<Extension, settings::Store>, present: &[u16]) {
        let class = class_id::CONNECTION;
        assert_eq!(
            class_attribute(dev, class, attr::CLASS_MAX_INSTANCE),
            present.last().copied().unwrap_or(0)
        );
        assert_eq!(
            usize::from(class_attribute(dev, class, attr::CLASS_NUM_INSTANCES)),
            present.len()
        );
        for instance in 1..=6 {
            let get = Request::get_attribute(class, instance, 100);
            let expected = if present.contains(&instance) {
                Ok(0)
            } else {
                Err(CipError::ObjectDoesNotExist.into())
            };
            assert_eq!(dev.dispatch(get, &mut []), expected, "instance {instance}");
        }
    }

    let mut dev = device(DeviceMode::Group2Only);
    dev.configure_poll(IoMapping::new(AssemblyEndpoint::new(8, 1), None))
        .unwrap();
    for time in [1_000, 2_000] {
        dev.tx_result(TxOutcome::Sent);
        dev.on_time(time);
    }
    check(&mut dev, &[]);
    for (id, body, reply, present) in [
        (
            0x416,
            &[1, 0x4b, 3, 1, 3, 1][..],
            &[1, 0xcb, 0][..],
            &[1, 2][..],
        ),
        (0x414, &[1, 0x10, 5, 2, 9, 0, 0], &[1, 0x90, 0, 0], &[1, 2]),
        (0x416, &[1, 0x4c, 3, 1, 1], &[1, 0xcc], &[2]),
        (0x416, &[1, 0x4c, 3, 1, 2], &[1, 0xcc], &[]),
    ] {
        dev.on_frame(&CanFrame::from_raw(id, body).unwrap())
            .unwrap();
        assert_eq!(dev.pending_frame().unwrap().data(), reply);
        dev.tx_result(TxOutcome::Sent);
        check(&mut dev, present);
    }
}

#[cfg(feature = "multiple-service-packet")]
#[test]
fn allocation_services_validate_the_embedded_path_before_rejecting_local_access() {
    use devicenet_core::protocol::service;

    let mut dev = device(DeviceMode::Local);
    // The first request incorrectly names an attribute. The second targets the
    // DeviceNet instance but only a wire peer may allocate or release connections.
    let data = [
        2, 0, 6, 0, 16, 0, // count, offsets
        0x4b, 3, 0x20, 3, 0x24, 1, 0x30, 5, 1, 1, // Allocate 0x03/1/5
        0x4c, 2, 0x20, 3, 0x24, 1, 1, // Release 0x03/1
    ];
    let request = Request::service(
        service::MULTIPLE_SERVICE_PACKET,
        class_id::MESSAGE_ROUTER,
        1,
        &data,
    );
    let mut reply = [0; 14];
    assert_eq!(
        dev.dispatch(request, &mut reply),
        Err(CipError::EmbeddedServiceError.into())
    );
    assert_eq!(
        reply,
        [
            2, 0, 6, 0, 10, 0, // count, offsets
            0xcb, 0, 4, 0, // PathSegmentError
            0xcc, 0, 8, 0, // ServiceNotSupported
        ]
    );
}
