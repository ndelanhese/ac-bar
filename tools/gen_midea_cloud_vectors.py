"""Generate Midea cloud test vectors (NetHome Plus and SmartHome) from msmart-ng (the reference).

Regenerate (from the repo root):
    python3 -m venv tools/.venv && tools/.venv/bin/pip install msmart-ng==2026.11.1
    tools/.venv/bin/python tools/gen_midea_cloud_vectors.py > tests/fixtures/midea_cloud_vectors.json
Keep the msmart-ng pin unless you mean to re-baseline.

Only msmart-ng's own pure functions and constants are read:
  - `NetHomePlusCloud._Security().sign(url, body)`             NetHome Plus form signature
  - `NetHomePlusCloud._Security().encrypt_password(id, pw)`    NetHome Plus login `password`
  - `NetHomePlusCloud.CLOUD_CREDENTIALS`, `DEFAULT_CLOUD_REGION` the public default accounts
  - `SmartHomeCloud._Security().sign(data, random)`            request signature (header `sign`)
  - `SmartHomeCloud._Security().encrypt_password(login_id, pw)` login field `password`
  - `SmartHomeCloud._Security().encrypt_iam_password(...)`      login field `iampwd`
  - `msmart.lan.Security.udpid(device_id.to_bytes(6, endian))`  getToken field `udpid`
The cloud classes are never constructed and nothing is sent anywhere. The default accounts are
msmart-ng's public library defaults (what `msmart-ng discover` uses with no --account); they
are copied so the Rust constants can be checked against the oracle. Every other input is
synthetic (made-up login ids, passwords, bodies and device ids); never a user's credentials or
device data. Inputs are ASCII because msmart-ng encodes them as ASCII.
"""
import json

from msmart.cloud import NetHomePlusCloud, SmartHomeCloud
from msmart.const import DEFAULT_CLOUD_REGION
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

nethome = NetHomePlusCloud._Security()
NETHOME_SIGN = [
    ("https://mapp.appsmb.com/v1/user/login/id/get",
     {"appId": "1017", "src": "1017", "format": 2, "clientType": 1, "language": "en_US",
      "deviceId": "0011223344556677", "stamp": "20261210120000", "sessionId": "",
      "loginAccount": "user+tag@example.com"}),
    ("/v1/iot/secure/getToken",
     {"udpid": "abc", "applianceCodes": "123", "sessionId": "s e+s/s", "b": "1,2", "a": "x&y=z"}),
    ("/v1/user/login", {}),
]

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
    "nethome": {
        "app_id": NetHomePlusCloud.APP_ID,
        "base_url": NetHomePlusCloud.BASE_URL,
        "app_key": NetHomePlusCloud._Security.APP_KEY,
        "default_region": DEFAULT_CLOUD_REGION,
        "default_accounts": {r: list(c) for r, c in NetHomePlusCloud.CLOUD_CREDENTIALS.items()},
        "sign": [{"url": u, "body": {k: str(v) for k, v in b.items()}, "sign": nethome.sign(u, b)}
                 for u, b in NETHOME_SIGN],
        "password": [
            {"login_id": lid, "password": pw, "password_hash": nethome.encrypt_password(lid, pw)}
            for lid, pw in PASSWORDS
        ],
    },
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
