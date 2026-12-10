"""Generate Midea SmartHome (MSmartHome) cloud test vectors from msmart-ng (the reference).

Regenerate (from the repo root):
    python3 -m venv tools/.venv && tools/.venv/bin/pip install msmart-ng==2026.11.1
    tools/.venv/bin/python tools/gen_midea_cloud_vectors.py > tests/fixtures/midea_cloud_vectors.json
Keep the msmart-ng pin unless you mean to re-baseline.

Only msmart-ng's own pure functions are called:
  - `SmartHomeCloud._Security().sign(data, random)`            request signature (header `sign`)
  - `SmartHomeCloud._Security().encrypt_password(login_id, pw)` login field `password`
  - `SmartHomeCloud._Security().encrypt_iam_password(...)`      login field `iampwd`
  - `msmart.lan.Security.udpid(device_id.to_bytes(6, endian))`  getToken field `udpid`
`SmartHomeCloud` itself is never constructed: without an account it would pick msmart-ng's
built-in shared accounts, which ac-bar never uses. Every input is synthetic (made-up login ids,
passwords, bodies and device ids); never real credentials or device data. Inputs are ASCII
because msmart-ng encodes them as ASCII.
"""
import json

from msmart.cloud import SmartHomeCloud
from msmart.lan import Security

sec = SmartHomeCloud._Security(use_china_server=False)

SIGN = [
    ('{"appId": "1010", "loginAccount": "user@example.com"}', "00112233445566778899aabbccddeeff"),
    ("{}", "0" * 32),
    ('{"udpid":"abc","applianceCodes":"123"}', "fedcba9876543210fedcba9876543210"),
]
PASSWORDS = [
    ("0123456789abcdef0123456789abcdef", "correct horse battery staple"),
    ("dummy-login-id", "p@ss:word/123"),
    ("", "x"),
]
DEVICE_IDS = [0x1234_5678_9ABC, 1, 151732605164864, (1 << 48) - 1]

out = {
    "msmart_ng": "2026.11.1",
    "sign": [{"data": d, "random": r, "sign": sec.sign(d, r)} for d, r in SIGN],
    "password": [
        {
            "login_id": lid,
            "password": pw,
            "password_hash": sec.encrypt_password(lid, pw),
            "iampwd": sec.encrypt_iam_password(lid, pw),
        }
        for lid, pw in PASSWORDS
    ],
    "udpid": [
        {
            "device_id": str(d),
            "little": Security.udpid(d.to_bytes(6, "little")).hex(),
            "big": Security.udpid(d.to_bytes(6, "big")).hex(),
        }
        for d in DEVICE_IDS
    ],
}
print(json.dumps(out, indent=2))
