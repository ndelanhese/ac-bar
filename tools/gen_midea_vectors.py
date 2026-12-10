"""Generate Midea LAN V3 test vectors from msmart-ng (the reference implementation).

Regenerate (from the repo root):
    python3 -m venv tools/.venv && tools/.venv/bin/pip install msmart-ng==2026.11.1
    tools/.venv/bin/python tools/gen_midea_vectors.py > tests/fixtures/midea_vectors.json
The committed vectors were generated with msmart-ng 2026.11.1; a newer release may change the
bytes, so keep the pin unless you mean to re-baseline.

Deterministic: dummy token/key/ids only (never real credentials). msmart-ng randomness is pinned:
  - V3 padding: `msmart.lan.get_random_bytes` patched to return zero bytes.
  - V2 timestamp: `_Packet._timestamp` patched to the fixed TIMESTAMP below.
  - Inner message id: `Command._message_id` reset before every command so the next id is known.
msmart-ng only encodes requests; device responses are built here and then round-tripped through
msmart-ng's own decoders (`_get_local_key`, `_process_packet`, `_Packet.decode`, `Response.construct`),
which assert they are valid. Expected AcState fields use the mapping documented in src/drivers/midea.rs.
"""
import asyncio
import json
import math
from hashlib import sha256

import msmart.lan as lan
from msmart.base_device import Device
from msmart.const import DeviceType, FrameType
from msmart.crc8 import calculate as crc8
from msmart.device.AC.command import Command, GetStateCommand, Response, StateResponse
from msmart.device.AC.device import AirConditioner as AC
from msmart.frame import Frame

TOKEN = bytes(range(64))
KEY = bytes(range(0x40, 0x60))
DEVICE_ID = 0x0000_1234_5678_9ABC
TIMESTAMP = bytes([12, 34, 56, 11, 10, 12, 26, 20])  # msmart order: cs, s, min, h, d, mon, yy, cc
SEED = sha256(b"ac-bar dummy seed").digest()  # device-chosen handshake secret (dummy)

lan.get_random_bytes = lambda n: bytes(n)
lan._Packet._timestamp = classmethod(lambda cls: TIMESTAMP)


def h(b: bytes) -> str:
    return b.hex()


def set_next_msg_id(msg_id: int) -> None:
    Command._message_id = (msg_id - 1) & 0xFF


# --- model mapping (mirrors src/drivers/midea.rs) ---
MODE_NAME = {1: "auto", 2: "cool", 3: "dry", 4: "heat", 5: "fan", 6: "dry"}
MODE_CODE = {"auto": AC.OperationalMode.AUTO, "cool": AC.OperationalMode.COOL, "dry": AC.OperationalMode.DRY,
             "heat": AC.OperationalMode.HEAT, "fan": AC.OperationalMode.FAN_ONLY}
FAN_CODE = {"auto": AC.FanSpeed.AUTO, "low": AC.FanSpeed.LOW, "mid": AC.FanSpeed.MEDIUM, "high": AC.FanSpeed.HIGH}


def fan_name(v: int) -> str:
    if v > 100:
        return "auto"
    if v > 60:
        return "high"
    if v > 40:
        return "mid"
    return "low"


def model_from(resp: StateResponse) -> dict:
    return {
        "power": resp.power_on,
        "temp_c": min(max(math.floor(resp.target_temperature), 16), 30),
        "mode": MODE_NAME.get(resp.operational_mode, "fan"),
        "fan": fan_name(resp.fan_speed),
    }


# --- inner AA frames ---
def state_frame(p1, p2, p3, p7=0, p8=0, p9=0, p10=0, p13=0, p19=0, p21=0) -> bytes:
    body = bytes([0xC0, p1, p2, p3, 0x7F, 0x7F, 0x00, p7, p8, p9, p10, 0x66, 0xFF, p13, 0x00, 0x00, 0x00,
                  0x00, 0x00, p19, 0x00, p21, 0x00])
    f = Frame(DeviceType.AIR_CONDITIONER, FrameType.QUERY)
    return f.tobytes(body + bytes([crc8(body)]))


REAL_CAPTURES = [  # from msmart-ng device/AC/test_command.py (real devices)
    "aa1eac00000000000003c0004b1e7f7f000000000069630000000000000d33",
    "aa22ac00000000000303c0014566000000300010045eff00000000000000000069fdb9",
    "aa23ac00000000000303c00145660000003c0010045c6b20000000000000000000020d79",
    "aa23ac00000000000203c00188647f7f000000000063450c0056190000000000000497c3",
    "aa23ac00000000000203c00188647f7f000080000064450c00501d00000000000001508e",
]

SYNTH = [
    # (p1 power, p2 temp|half|mode, p3 fan, extras...)
    dict(p1=0x01, p2=(2 << 5) | 8, p3=102),                 # on, cool, 24, auto
    dict(p1=0x00, p2=(4 << 5) | 0x10 | 8, p3=40),          # off, heat, 24.5, low
    dict(p1=0x01, p2=(3 << 5) | 0, p3=60),                  # dry, 16, mid
    dict(p1=0x01, p2=(5 << 5) | 14, p3=80),                 # fan, 30, high
    dict(p1=0x01, p2=(1 << 5) | 5, p3=100),                 # auto, 21, max -> high
    dict(p1=0x01, p2=(6 << 5) | 6, p3=20),                  # smart dry -> dry, silent -> low
    dict(p1=0x01, p2=(0 << 5) | 6, p3=50),                  # unknown mode -> fan, custom 50 -> mid
    dict(p1=0x01, p2=(7 << 5) | 6, p3=0x80 | 61),           # unknown mode, high bit ignored, 61 -> high
    dict(p1=0x01, p2=(2 << 5), p3=102, p13=1),              # alt temp 13 -> clamp 16
    dict(p1=0x01, p2=(2 << 5) | 0x10, p3=102, p13=19),      # alt temp 31.5 -> clamp 30
    dict(p1=0x01, p2=(2 << 5) | 9, p3=102, p7=0x3C, p8=0xE0, p9=0x38, p10=0x07, p13=0x20, p19=55, p21=0x80),
]


def decode_vectors() -> list:
    out = []
    frames = [bytes.fromhex(x) for x in REAL_CAPTURES] + [state_frame(**s) for s in SYNTH]
    for fr in frames:
        resp = Response.construct(fr)
        assert isinstance(resp, StateResponse), fr.hex()
        out.append({
            "frame": h(fr),
            "msmart": {"power_on": resp.power_on, "target_temperature": resp.target_temperature,
                       "operational_mode": resp.operational_mode, "fan_speed": resp.fan_speed},
            "expected": model_from(resp),
        })
    return out


# --- set frames via AirConditioner.apply() (captures what msmart would really send) ---
captured = []


async def _capture(self, command):
    captured.append(command.tobytes())
    return []

Device._send_command = _capture


def encode_set(state: dict, prior: bytes | None, msg_id: int) -> bytes:
    dev = AC("127.0.0.1", DEVICE_ID, 6444)
    if prior is not None:
        dev._update_state(Response.construct(prior))
    prior_t = dev.target_temperature
    dev.power_state = state["power"]
    # Keep a half degree only when the whole-degree target is unchanged (src/drivers/midea.rs).
    dev.target_temperature = prior_t if (prior is not None and math.floor(prior_t) == state["temp_c"]) \
        else float(state["temp_c"])
    # Keep the unit's raw mode/fan while the model value is unchanged (src/drivers/midea.rs write-back).
    if prior is None or MODE_NAME.get(int(dev.operational_mode)) != state["mode"]:
        dev.operational_mode = MODE_CODE[state["mode"]]
    if prior is None or fan_name(int(dev.fan_speed)) != state["fan"]:
        dev.fan_speed = FAN_CODE[state["fan"]]
    captured.clear()
    set_next_msg_id(msg_id)
    asyncio.run(dev.apply())
    assert len(captured) == 1
    return captured[0]


def encode_vectors() -> list:
    states = [
        ({"power": True, "temp_c": 24, "mode": "cool", "fan": "auto"}, None, 1),
        ({"power": False, "temp_c": 16, "mode": "heat", "fan": "low"}, None, 2),
        ({"power": True, "temp_c": 17, "mode": "dry", "fan": "mid"}, None, 255),
        ({"power": True, "temp_c": 30, "mode": "fan", "fan": "high"}, None, 0),
        ({"power": True, "temp_c": 22, "mode": "auto", "fan": "auto"}, None, 77),
        # with a prior status: flags (swing, eco, turbo, sleep, fahrenheit, ...) are carried over
        ({"power": True, "temp_c": 25, "mode": "cool", "fan": "high"}, state_frame(**SYNTH[10]), 9),
        ({"power": False, "temp_c": 24, "mode": "heat", "fan": "low"}, state_frame(**SYNTH[1]), 10),  # keeps 24.5
        ({"power": True, "temp_c": 25, "mode": "heat", "fan": "low"}, state_frame(**SYNTH[1]), 11),   # drops .5
        ({"power": True, "temp_c": 27, "mode": "cool", "fan": "auto"}, bytes.fromhex(REAL_CAPTURES[2]), 12),
        # raw smart dry (6) and silent (20) survive a temperature change; max (100) survives power off
        ({"power": True, "temp_c": 23, "mode": "dry", "fan": "low"}, state_frame(**SYNTH[5]), 13),
        ({"power": False, "temp_c": 21, "mode": "auto", "fan": "high"}, state_frame(**SYNTH[4]), 14),
        # changed mode/fan send the model value
        ({"power": True, "temp_c": 22, "mode": "cool", "fan": "mid"}, state_frame(**SYNTH[5]), 15),
    ]
    return [{"state": s, "prior": h(p) if p else None, "msg_id": m, "frame": h(encode_set(s, p, m))}
            for s, p, m in states]


def query_vectors() -> list:
    out = []
    for m in (1, 200):
        set_next_msg_id(m)
        out.append({"msg_id": m, "frame": h(GetStateCommand().tobytes())})
    return out


# --- V2 (5A5A) and V3 (8370) packets ---
def v2_vectors(frames: list) -> list:
    out = []
    for fr in frames:
        pkt = lan._Packet.encode(DEVICE_ID, fr)
        assert lan._Packet.decode(pkt) == fr
        out.append({"frame": h(fr), "packet": h(pkt)})
    return out


def v3_vectors(v2_packets: list) -> dict:
    proto = lan._LanProtocolV3()
    hs_req = proto._encode_handshake_request(0, TOKEN)

    # Device handshake response: AES-CBC(key, seed) + SHA256(seed)
    data = lan.Security.encrypt_aes_cbc(KEY, SEED) + sha256(SEED).digest()
    hs_resp = proto._build_header(len(data), bytes([proto.PacketType.HANDSHAKE_RESPONSE])) + bytes(2) + data
    local_key = proto._get_local_key(KEY, memoryview(proto._process_packet(memoryview(hs_resp))))
    proto._local_key = local_key

    requests, responses = [], []
    for i, p in enumerate(v2_packets):
        pid = i + 1
        requests.append({"packet_id": pid, "data": h(p), "packet": h(proto._encode_encrypted_request(pid, p))})
        # Device response: same layout, type ENCRYPTED_RESPONSE (0x3)
        rem = (len(p) + 2) % 16
        pad = 16 - rem if rem else 0
        header = proto._build_header(len(p) + pad + 32, bytes([pad << 4 | proto.PacketType.ENCRYPTED_RESPONSE]))
        plain = pid.to_bytes(2, "big") + p + bytes(pad)
        resp = header + lan.Security.encrypt_aes_cbc(local_key, plain) + sha256(header + plain).digest()
        assert proto._process_packet(memoryview(resp)) == p
        responses.append({"packet": h(resp), "data": h(p)})
    return {"handshake_request": h(hs_req), "handshake_response": h(hs_resp), "local_key": h(local_key),
            "requests": requests, "responses": responses}


def main() -> None:
    dec = decode_vectors()
    enc = encode_vectors()
    qry = query_vectors()
    v2 = v2_vectors([bytes.fromhex(qry[0]["frame"]), bytes.fromhex(enc[0]["frame"]), bytes.fromhex(dec[5]["frame"])])
    v3 = v3_vectors([bytes.fromhex(x["packet"]) for x in v2])
    print(json.dumps({
        "generator": "tools/gen_midea_vectors.py (msmart-ng)",
        "params": {"token": h(TOKEN), "key": h(KEY), "device_id": DEVICE_ID, "timestamp": h(TIMESTAMP)},
        "query": qry, "encode": enc, "decode": dec, "v2": v2, "v3": v3,
    }, indent=1))


if __name__ == "__main__":
    main()
