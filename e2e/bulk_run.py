"""A whole bulk run through the real Platform and the real device service: upload, start, two phones, one unplugged midway, download.

The phones are simulated: they sign like the app does, written again here from docs/api/devices-v1.md, and make up their answers. No model runs.
Needs ekido_platform importable, and the device service running with DEVICES_URL, EKIDO_DEVICES_INTERNAL_TOKEN and Platform's sample list.
"""
import base64
import csv
import hashlib
import io
import json
import logging
import os
import re
import secrets
import time
import urllib.error
import urllib.request

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat
from ekido_platform.bulk_samples import prompt
from ekido_platform.main import Settings, create_app
from fastapi.testclient import TestClient

URL, TOKEN = os.environ["DEVICES_URL"], os.environ["EKIDO_DEVICES_INTERNAL_TOKEN"]
SITE = "https://ekido.example"
ROWS = 503
CONDITION = {"charging": True, "unmetered": True, "battery_percent": 90, "battery_temp_dc": 300}


class Phone:
    def __init__(self, invite: str):
        self.key, self.id, self.rows = Ed25519PrivateKey.generate(), "new", 0
        public = base64.b64encode(self.key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)).decode()
        status, joined = self.call("POST", "/v1/devices/join", {"invite": invite, "public_key": public, "platform": "android", "app_version": "e2e", "hardware": "Simulated"})
        assert status == 201, joined
        self.id = joined["device_id"]

    def call(self, method: str, path: str, body: dict | None = None):
        data = json.dumps(body).encode() if body is not None else b""
        now, nonce = str(int(time.time())), secrets.token_hex(16)
        text = "\n".join(["ekido-devices/v1", method, path, now, nonce, hashlib.sha256(data).hexdigest()])
        headers = {"X-Ekido-Device": self.id, "X-Ekido-Time": now, "X-Ekido-Nonce": nonce,
                   "X-Ekido-Signature": base64.b64encode(self.key.sign(text.encode())).decode()}
        request = urllib.request.Request(URL + path, method=method, data=data or None, headers=headers)
        try:
            with urllib.request.urlopen(request, timeout=10) as response:
                status, raw = response.status, response.read()
        except urllib.error.HTTPError as error:
            status, raw = error.code, error.read()
        return status, json.loads(raw) if raw else None

    def lease(self):
        status, piece = self.call("POST", "/v1/work/lease", {"condition": CONDITION, "models": []})
        assert status in (200, 204), piece
        return piece

    def answer(self, piece):
        answers = [{"index": r["index"], "text": answer_to(r["prompt"]), "tokens": 9} for r in piece["rows"]]
        result = self.call("POST", f"/v1/work/{piece['piece_id']}/result", {"lease": piece["lease"], "answers": answers, "milliseconds": 5, "condition": CONDITION})
        assert result == (200, {"accepted": True}), result
        self.rows += len(answers)


def answer_to(prompt: str) -> str:
    return "=about " + hashlib.sha256(prompt.encode()).hexdigest()[:12]  # starts like a formula on purpose


def main() -> None:
    logs = io.StringIO()
    logging.getLogger("ekido_platform.v1_accounts").addHandler(logging.StreamHandler(logs))
    app = create_app(Settings(_env_file=None, database_url="sqlite://", email_sender="log", site_url=SITE, cors_origins=[SITE], session_cookie_secure=False,
                              devices_url=URL, devices_token=TOKEN, bulk_model_sha256="a" * 64, bulk_model_bytes=1, bulk_model_url="https://example.com/m.gguf"))
    site = TestClient(app, headers={"Origin": SITE})
    site.post("/v1/auth/email/start", json={"email": "e2e@example.com"})
    assert site.post("/v1/auth/email/verify", json={"token": re.search(r"token=([\w-]+)", logs.getvalue()).group(1)}).status_code == 200
    base = f"/v1/orgs/{site.post('/v1/orgs', json={'name': 'E2E'}).json()['org_id']}/bulk-runs"

    sample = site.get(f"{base}/sample.csv", params={"model_id": "sample-product-descriptions"}).text.splitlines()
    run = site.post(base, json={"model_id": "sample-product-descriptions", "file_name": "e2e.csv", "csv": "\n".join(sample[: ROWS + 1])}).json()
    path = f"{base}/{run['run_id']}"
    started = site.post(f"{path}/start")
    assert started.status_code == 200, started.text

    lost, steady, third = (Phone(invite()) for _ in range(3))
    seen = []
    for turn in range(2000):
        piece = lost.lease() if turn < 20 else None
        if piece and turn < 19:
            lost.answer(piece)
        elif piece:  # unplugged: the app gives the piece back and stops
            assert lost.call("POST", f"/v1/work/{piece['piece_id']}/release", {"lease": piece["lease"], "reason": "unplugged"})[0] == 204
        for phone in (steady, third):
            piece = phone.lease()
            if piece:
                phone.answer(piece)
        if turn % 10 == 0:
            now = site.get(path).json()
            seen.append(now["rows_done"])
            if now["status"] == "done":
                break
    assert now["status"] == "done", now
    assert seen == sorted(seen), "rows_done never goes down"

    rows = list(csv.reader(io.StringIO(site.get(f"{path}/results.csv").text)))
    expected = [next(csv.reader([line]))[0] for line in sample[1 : ROWS + 1]]
    assert rows == [["attributes", "answer"], *([row, "'" + answer_to(prompt(row))] for row in expected)]

    paid = 0
    for phone in (lost, steady, third):
        total = phone.call("GET", "/v1/devices/me")[1]["total"]
        assert (total["rows"], total["milli_paise"]) == (phone.rows, phone.rows * 250), (total, phone.rows)
        paid += total["rows"]
    assert ROWS <= paid < ROWS * 1.6, paid
    assert "phone" not in json.dumps(now).lower() and lost.id not in json.dumps(now)
    print(f"OK: {ROWS} rows done and downloaded; {paid} rows paid, because some pieces are done twice; progress seen: {seen}")


def invite() -> str:
    request = urllib.request.Request(f"{URL}/internal/invites", method="POST", data=b"", headers={"X-Internal-Token": TOKEN})
    with urllib.request.urlopen(request, timeout=10) as response:
        return json.loads(response.read())["invite"]


if __name__ == "__main__":
    main()
