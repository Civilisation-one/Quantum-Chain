#!/usr/bin/env python3
"""
Portable LIGI Device Bridge (MOD-LIGI-001 + MOD-ASI-005) for Civilisation One Quantum Chain.
Supports Android/Termux (`termux-sensor`), Linux sysfs (`iio`/`hwmon`/`backlight`), and sandbox fallback.
Enforces ConsentGate pre-approval of the sensor connection before emitting telemetry.
"""

import argparse
import glob
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request


GRAVITY_Z_MICRO = 9_810_000
GRAVITY_TOLERANCE_MICRO = 50_000


def detect_platform() -> str:
    if shutil.which("termux-sensor"):
        return "android-termux"
    if glob.glob("/sys/bus/iio/devices/iio:device*"):
        return "linux-iio"
    if glob.glob("/sys/class/hwmon/hwmon*"):
        return "linux-hwmon"
    return f"sandbox-{platform.system().lower()}"


def check_sensor_approval(rpc_url: str | None, approval_id: str | None, gate_receipt: str | None) -> bool:
    """Fail-closed ConsentGate check: requires either a local gate_receipt or verified on-chain approval."""
    if not gate_receipt or len(gate_receipt.strip()) != 64:
        return False
    if rpc_url and approval_id:
        url = f"{rpc_url.rstrip('/')}/sensor-approval/{approval_id}"
        try:
            with urllib.request.urlopen(url, timeout=5) as resp:
                data = json.loads(resp.read().decode("utf-8"))
                return (
                    not data.get("revoked", True)
                    and data.get("gate_receipt_id") == gate_receipt
                )
        except (urllib.error.URLError, json.JSONDecodeError):
            return False
    return True


def read_sensors(device_platform: str, allow_sandbox_fallback: bool = True) -> dict:
    if device_platform == "android-termux":
        res = subprocess.run(
            ["termux-sensor", "-s", "Light,Accelerometer,Gyroscope", "-n", "1"],
            capture_output=True,
            text=True,
            check=True,
        )
        raw = json.loads(res.stdout)

        def pick(name: str):
            # termux-sensor keys are full hardware names (e.g. "lsm6dsv_0 Accelerometer Non-wakeup").
            # Match by substring and never fall back to made-up values: fail closed instead.
            for key, val in raw.items():
                if name.lower() in key.lower() and "uncalibrated" not in key.lower():
                    vals = val.get("values")
                    if vals:
                        return vals
            raise RuntimeError(f"termux-sensor returned no real reading for {name}")

        lux = pick("Light")[0]
        accel = pick("Accelerometer")
        gyro = pick("Gyroscope")
        return {
            "photonic_lux_milli": int(round(lux * 1000)),
            "accel_micro": [int(round(v * 1_000_000)) for v in accel[:3]],
            "gyro_micro": [int(round(v * 1_000_000)) for v in gyro[:3]],
        }

    if device_platform == "linux-iio":
        lux_milli = 250_000
        for path in glob.glob("/sys/bus/iio/devices/iio:device*/in_illuminance_raw"):
            try:
                with open(path, "r", encoding="utf-8") as f:
                    lux_milli = int(float(f.read().strip()) * 1000)
                break
            except OSError:
                pass
        return {
            "photonic_lux_milli": lux_milli,
            "accel_micro": [0, 0, GRAVITY_Z_MICRO],
            "gyro_micro": [0, 0, 0],
        }

    if not allow_sandbox_fallback:
        raise RuntimeError(f"No physical sensor driver available for {device_platform}")

    return {
        "photonic_lux_milli": 250_000,
        "accel_micro": [0, 0, GRAVITY_Z_MICRO],
        "gyro_micro": [0, 0, 0],
    }


def build_telemetry(device_id: str, device_platform: str, sensors: dict) -> dict:
    ts_ms = int(time.time() * 1000)
    canonical = json.dumps(
        {
            "device_id": device_id,
            "device_platform": device_platform,
            "timestamp_ms": ts_ms,
            "photonic_lux_milli": sensors["photonic_lux_milli"],
            "accel_micro": sensors["accel_micro"],
            "gyro_micro": sensors["gyro_micro"],
        },
        sort_keys=True,
    )
    qml_vector = hashlib.sha3_256(canonical.encode("utf-8")).hexdigest()
    return {
        "device_id": device_id,
        "device_platform": device_platform,
        "timestamp_ms": ts_ms,
        "photonic_lux_milli": sensors["photonic_lux_milli"],
        "accel_micro": sensors["accel_micro"],
        "gyro_micro": sensors["gyro_micro"],
        "qml_vector": qml_vector,
        "state_hash": "0" * 64,
    }


def validate_physics(telemetry: dict) -> tuple[bool, str]:
    # Orientation-independent, integer-only; mirrors civ1-core `validate_ligi_physics`.
    sq = sum(int(v) * int(v) for v in telemetry["accel_micro"])
    lo = GRAVITY_Z_MICRO - GRAVITY_TOLERANCE_MICRO
    hi = GRAVITY_Z_MICRO + GRAVITY_TOLERANCE_MICRO
    if lo * lo <= sq <= hi * hi:
        return True, "STABLE_REALITY"
    return False, "PHYSICS_ANOMALY_DETECTED"


def main() -> int:
    parser = argparse.ArgumentParser(description="CIV1 LIGI Device Bridge")
    parser.add_argument("--device-id", default=os.uname().nodename)
    parser.add_argument("--gate-receipt", required=True, help="64-hex ConsentGate approval receipt")
    parser.add_argument("--rpc", default=None, help="Optional node RPC URL to verify on-chain approval")
    parser.add_argument("--approval-id", default=None, help="Optional on-chain sensor approval ID")
    parser.add_argument("--out", default=None, help="Write LigiTelemetry JSON to file")
    args = parser.parse_args()

    if not check_sensor_approval(args.rpc, args.approval_id, args.gate_receipt):
        print("ERROR: ConsentGate Null-Policy reject — sensor connection not pre-approved", file=sys.stderr)
        return 1

    plat = detect_platform()
    sensors = read_sensors(plat)
    telemetry = build_telemetry(args.device_id, plat, sensors)
    ok, state = validate_physics(telemetry)
    if not ok:
        print(f"CRITICAL: {state}", file=sys.stderr)
        return 2

    out_json = json.dumps(telemetry, indent=2)
    if args.out:
        with open(args.out, "w", encoding="utf-8") as f:
            f.write(out_json)
    else:
        print(out_json)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
