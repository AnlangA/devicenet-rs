use devicenet_core::{
    CanFrame, CipError, ExplicitError, MacId, MessageBodyFormat, ObjectPath, Request,
    UCMM_INSTANCE, UcmmResponder,
};

#[test]
fn scanner_reserves_producer_four_and_protects_it_during_the_watchdog_reuse_delay() {
    // DeviceNet Vol. 3 Ed. 1.16 §§2-7.2.1, 2-7.2.7, 3-3. Local scanner policy
    // dedicates G3 ID 4 to its target role and the other IDs to client/proxy traffic.
    let mut server = UcmmResponder::for_scanner();
    let local = MacId::new(7).unwrap();
    let mut reply = [0; 4];
    assert_eq!(server.body_format(), None);
    server.set_body_formats(0x0f).unwrap();
    for (selection, error) in [(0x00, (2, 1)), (0x10, (2, 1)), (0xf0, (0x20, 1))] {
        assert_eq!(
            server
                .management(3, 0x4b, &[2, selection], 100, &mut reply)
                .map_err(ExplicitError::codes),
            Err(error)
        );
    }
    assert_eq!(
        server.management(3, 0x4b, &[2, 0x32], 100, &mut reply),
        Ok(4)
    );
    let [inst_lo, inst_hi] = UCMM_INSTANCE.to_le_bytes();
    assert_eq!(reply, [2, 4, inst_lo, inst_hi]);
    assert_eq!(
        server.body_format(),
        Some(MessageBodyFormat::SixteenSixteen)
    );
    let frame = CanFrame::new(0x683, &[0x47, 0x0e]).unwrap();
    assert_eq!(
        server.connected_route(local, &frame, 0x47),
        Some((0x707, 0x43))
    );
    assert_eq!(server.connected_route(local, &frame, 0x46), None);
    assert_eq!(
        server.set_body_formats(1),
        Err(CipError::ObjectStateConflict)
    );
    server.close(200);
    assert_eq!(server.body_format(), None);
    assert_eq!(
        server
            .management(4, 0x4b, &[0, 0x31], 10_199, &mut reply)
            .map_err(ExplicitError::codes),
        Err((2, 3))
    );
    assert_eq!(
        server.management(4, 0x4b, &[0, 0x31], 10_200, &mut reply),
        Ok(4)
    );
    assert_eq!(reply[1], 4);
}

#[test]
fn verifies_public_inputs_before_allocating_or_committing_an_object_write() {
    // DeviceNet Vol. 3 Ed. 1.16 §2-7.2.1; CIP Vol. 1 Ed. 3.37 §3-4.
    let mut server = UcmmResponder::new();
    let mut reply = [0xee; 4];
    assert_eq!(
        server
            .management(64, 0x4b, &[0, 0x30], 0, &mut reply)
            .map_err(ExplicitError::codes),
        Err((0x20, 0xff))
    );
    assert_eq!(
        server
            .management(1, 0x4b, &[0, 0x30], 0, &mut reply[..3])
            .map_err(ExplicitError::codes),
        Err((0x11, 0xff))
    );
    assert_eq!(reply, [0xee; 4]);
    assert!(!server.is_open());
    server
        .management(1, 0x4b, &[0, 0x30], 0, &mut reply)
        .unwrap();
    let deadline = server.next_deadline();
    let path = ObjectPath {
        class: 5,
        instance: UCMM_INSTANCE,
        attribute: Some(9),
    };
    let req = Request {
        service: 0x10,
        path,
        data: &[25, 0],
    };
    assert_eq!(
        server.object(MacId::new(3).unwrap(), req, &mut [0], 10),
        Err(CipError::ReplyDataTooLarge)
    );
    assert_eq!(server.next_deadline(), deadline);
    assert_eq!(
        server.object(MacId::new(3).unwrap(), req, &mut reply, 10),
        Ok(2)
    );
    assert_eq!(server.next_deadline(), Some(110));
}
