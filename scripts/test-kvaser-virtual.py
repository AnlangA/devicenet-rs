"""Exercise the DeviceNet C ABI through two Kvaser virtual CAN channels on Windows.

Build devicenet-ffi as a release cdylib with the default features and
--cfg devicenet_staticlib, then run this file from the workspace.
"""
import ctypes as c
from contextlib import ExitStack
from pathlib import Path
from time import monotonic_ns, sleep


class Frame(c.Structure):
    _fields_ = [("id", c.c_uint16), ("length", c.c_uint8), ("data", c.c_uint8 * 8)]


class Config(c.Structure):
    _fields_ = [
        ("serial_number", c.c_uint32),
        ("vendor_id", c.c_uint16),
        ("product_code", c.c_uint16),
        ("cos_sample_period_ms", c.c_uint16),
        ("major_revision", c.c_uint8),
        ("minor_revision", c.c_uint8),
        ("mac_id", c.c_uint8),
        ("baud_rate", c.c_uint8),
        ("mode", c.c_uint8),
        ("mac_switch_mode", c.c_uint8),
        ("baud_switch_mode", c.c_uint8),
        ("mac_switch_value", c.c_uint8),
        ("baud_switch_value", c.c_uint8),
    ]


def check(status, operation):
    if status < 0:
        raise RuntimeError(f"{operation} returned {status}")
    return status


def transfer(bus, source, target, frame):
    check(bus.canWriteWait(source, frame.id, frame.data, frame.length, 2, 1000), "CAN write")
    received = Frame()
    identifier, length, flags, stamp = c.c_long(), c.c_uint(), c.c_uint(), c.c_ulong()
    check(bus.canReadWait(target, c.byref(identifier), received.data, c.byref(length),
                          c.byref(flags), c.byref(stamp), 1000), "CAN read")
    if identifier.value != frame.id or length.value != frame.length or flags.value & 0x20:
        raise RuntimeError("unexpected CAN frame or driver error flag")
    received.id, received.length = identifier.value, length.value
    if bytes(received.data[:received.length]) != bytes(frame.data[:frame.length]):
        raise RuntimeError("CAN payload mismatch")
    return received


def main():
    root = Path(__file__).resolve().parents[1]
    stack = c.CDLL(str(root / "target/release/devicenet_ffi.dll"))
    bus = c.WinDLL("canlib32.dll")
    bus.canInitializeLibrary()
    count = c.c_int()
    check(bus.canGetNumberOfChannels(c.byref(count)), "enumerate CAN channels")
    virtual = []
    for i in range(count.value):
        caps, name = c.c_uint32(), c.create_string_buffer(256)
        check(bus.canGetChannelData(i, 1, c.byref(caps), c.sizeof(caps)), "channel capabilities")
        check(bus.canGetChannelData(i, 13, name, len(name)), "channel name")
        if caps.value & 0x10000 and b"virtual" in name.value.lower():
            virtual.append((i, name.value.decode()))
    if len(virtual) < 2:
        raise RuntimeError("two Kvaser virtual channels on the same virtual bus are required")
    with ExitStack() as cleanup:
        channels = []
        for index, _ in virtual[:2]:
            handle = check(bus.canOpenChannel(index, 0x20), "open virtual channel")
            cleanup.callback(bus.canClose, handle)
            check(bus.canSetBusParams(handle, -4, 0, 0, 0, 0, 0), "set 125 kbit/s")
            check(bus.canBusOn(handle), "start bus")
            cleanup.callback(bus.canBusOff, handle)
            channels.append(handle)
        device, controller = channels
        storage = (c.c_uint64 * 512)()  # DN_DEVICE_STORAGE_BYTES = 4096
        config = Config(serial_number=123, vendor_id=7, product_code=1, cos_sample_period_ms=0,
                        major_revision=1, minor_revision=0, mac_id=2, baud_rate=0, mode=1)
        check(
            stack.dn_device_init(
                storage, c.c_size_t(c.sizeof(storage)), c.byref(config), 26, None
            ),
            "init device",
        )
        cleanup.callback(stack.dn_device_deinit, storage)
        start = monotonic_ns()
        def tick():
            check(stack.dn_device_on_time(storage, c.c_uint64((monotonic_ns() - start) // 1_000_000)), "clock")
        def send_device():
            frame, token = Frame(), c.c_uint32()
            check(stack.dn_device_pending_tx(storage, c.byref(frame), c.byref(token)), "pending TX")
            received = transfer(bus, device, controller, frame)
            tick()
            check(stack.dn_device_tx_complete(storage, token, 1), "TX complete")
            return received
        for _ in range(2):
            probe = send_device()
            assert (probe.id, probe.length) == (0x417, 7)
            sleep(1.005)
            tick()
        for identifier, request, expected in [
            (0x416, [1, 0x4b, 3, 1, 1, 1], [1, 0xcb, 0]),
            (0x414, [1, 0x0e, 1, 1, 2], [1, 0x8e, 26, 0]),
            (0x416, [1, 0x4c, 3, 1, 1], [1, 0xcc]),
        ]:
            frame = Frame(identifier, len(request), (c.c_uint8 * 8)(*request))
            received = transfer(bus, controller, device, frame)
            check(stack.dn_device_on_frame(storage, c.byref(received)), "device RX")
            response = send_device()
            assert response.id == 0x413 and list(response.data[:response.length]) == expected
        print(f"{virtual[0][1]} <-> {virtual[1][1]}: duplicate MAC, allocation, Identity read and release passed")


if __name__ == "__main__":
    main()
