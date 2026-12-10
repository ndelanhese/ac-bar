"""Generate Midea UDP discovery reply vectors, checked by msmart-ng (the reference implementation).

Regenerate (from the repo root):
    tools/.venv/bin/python tools/gen_discovery_vectors.py > tests/fixtures/midea_discovery.json

msmart-ng only decodes discovery replies (msmart/discover.py `Discover._get_device_version` and
`_get_device_info`), so the replies are built here with msmart-ng's own `Security.encrypt_aes` and
then decoded by those two functions, whose output becomes the expected values. Every value is a
dummy (documentation IP range, made-up ids and serials); never real device data.

Reply layout (msmart-ng 2026.11.1):
  V2: `5A 5A ...` 40-byte header (device id: 6 bytes little-endian at [20..26]), AES-128-ECB/PKCS7
      body under md5(SIGN_KEY), 16-byte trailer.
  V3: 8-byte `83 70` header, then a V2 packet, then a 16-byte trailer.
  Decrypted body: IP reversed at [0..4], port u16le at [4..6], serial at [8..40], name length at
  [40], name at [41..], where the device type is the hex after the first `_` of the name.
"""
import asyncio
import json
from hashlib import md5

from msmart.const import DISCOVERY_MSG
from msmart.discover import Discover
from msmart.lan import Security


def body(ip: str, port: int, sn: str, name: str, extra: bytes = b"") -> bytes:
    ip_rev = bytes(reversed([int(x) for x in ip.split(".")]))
    sn_b = sn.encode().ljust(32, b"\0")[:32]
    n = name.encode()
    return ip_rev + port.to_bytes(2, "little") + b"\0\0" + sn_b + bytes([len(n)]) + n + extra


def v2(device_id: int, plain: bytes) -> bytes:
    enc = Security.encrypt_aes(plain)
    header = bytearray(40)
    header[0:2] = b"\x5a\x5a"
    header[2:4] = b"\x01\x11"
    total = 40 + len(enc) + 16
    header[4:6] = total.to_bytes(2, "little")
    header[6:8] = b"\x20\x00"
    header[20:26] = device_id.to_bytes(6, "little")
    packet = bytes(header) + enc
    return packet + md5(packet + Security.SIGN_KEY).digest()


def v3(inner: bytes) -> bytes:
    size = len(inner) + 16
    head = b"\x83\x70" + size.to_bytes(2, "big") + b"\x20\x00\x00\x00"
    return head + inner + bytes(range(16))


CASES = [
    # name, version, from_ip, reported_ip, port, device_id, sn, ssid name
    ("v3_ac", 3, "192.0.2.10", "192.0.2.10", 6444, 0x0000_1234_5678_9ABC,
     "000000P0000000Q1DUMMYSERIAL00000", "net_ac_ABCD"),
    ("v2_ac", 2, "192.0.2.11", "192.0.2.11", 6444, 0x0000_0000_0000_0042,
     "000000P0000000Q1DUMMYSERIAL00001", "net_ac_0042"),
    # The payload IP disagrees with the sender: the sender address wins (as in msmart-ng).
    ("v3_ip_mismatch", 3, "192.0.2.12", "198.51.100.7", 6444, 0x0000_0000_00AB_CDEF,
     "000000P0000000Q1DUMMYSERIAL00002", "net_ac_CDEF"),
    # A dehumidifier (type A1): parsed, then left out by the AC filter.
    ("v3_dehumidifier", 3, "192.0.2.13", "192.0.2.13", 6444, 0x0000_0000_0000_0A1A,
     "000000P0000000Q1DUMMYSERIAL00003", "net_a1_0A1A"),
]


async def main() -> None:
    out = {"discovery_msg": DISCOVERY_MSG.hex(), "ports": [6445, 20086], "replies": []}
    for name, ver, src, reported, port, dev_id, sn, ssid in CASES:
        inner = v2(dev_id, body(reported, port, sn, ssid, extra=bytes(range(20))))
        packet = v3(inner) if ver == 3 else inner
        assert Discover._get_device_version(packet) == ver
        info = await Discover._get_device_info(src, ver, packet)
        out["replies"].append({
            "name": name,
            "from": src,
            "packet": packet.hex(),
            "expected": {
                "host": info["ip"],
                "port": info["port"],
                "device_id": str(info["device_id"]),
                "sn": info["sn"],
                "name": info["name"],
                "device_type": info["device_type"],
                "version": info["version"],
            },
        })
    print(json.dumps(out, indent=2))


asyncio.run(main())
