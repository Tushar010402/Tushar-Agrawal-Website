"""NativeClient contract tests against fake engines (POSIX shell scripts).

The real engine is exercised end to end by deploy/mac_smoke.py; these tests
pin the wrapper's behaviour when the engine misbehaves.
"""

from __future__ import annotations

import hashlib
import os
import stat
import sys
import time
from pathlib import Path

import pytest

from qauth.v3 import NativeClient

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="POSIX fake engines")


def engine(tmp_path: Path, body: str) -> str:
    path = tmp_path / "fake-engine"
    path.write_text("#!/bin/sh\n" + body + "\n")
    path.chmod(stat.S_IRWXU)
    return str(path)


OK = 'while read line; do echo \'{"ok":true,"value":{"key_id":"ab"}}\'; done'


def test_round_trip_and_close(tmp_path: Path) -> None:
    with NativeClient(engine(tmp_path, OK)) as client:
        assert client.call("public_keys") == {"key_id": "ab"}
        assert client.call("public_keys") == {"key_id": "ab"}
    with pytest.raises(RuntimeError, match="closed"):
        client.call("public_keys")


def test_relative_path_and_reserved_field_refused(tmp_path: Path) -> None:
    with pytest.raises(ValueError):
        NativeClient("fake-engine")
    with NativeClient(engine(tmp_path, OK)) as client, pytest.raises(ValueError):
        client.call("x", op="y")


@pytest.mark.parametrize(
    "body",
    [
        "read line; echo 'not json'",
        "read line; printf 'no newline'",
        "read line; exit 0",
        "read line; head -c 300000 /dev/zero | tr '\\0' 'a'; echo",
    ],
)
def test_malformed_responses_kill_the_client(tmp_path: Path, body: str) -> None:
    client = NativeClient(engine(tmp_path, body))
    with pytest.raises(RuntimeError, match="unavailable"):
        client.call("public_keys")
    with pytest.raises(RuntimeError, match="closed"):
        client.call("public_keys")
    client.close()


@pytest.mark.parametrize(
    "line",
    ['{"ok":false,"error":"invalid_request"}', '{"ok":true,"value":[1]}', "[1,2]"],
)
def test_rejections_are_errors(tmp_path: Path, line: str) -> None:
    body = "while read l; do echo '" + line + "'; done"
    with (
        NativeClient(engine(tmp_path, body)) as client,
        pytest.raises(RuntimeError, match="rejected"),
    ):
        client.call("public_keys")


def test_deadline_kills_a_hung_engine(tmp_path: Path) -> None:
    client = NativeClient(engine(tmp_path, "read line; sleep 30"), timeout=0.5)
    started = time.monotonic()
    with pytest.raises(RuntimeError, match="unavailable"):
        client.call("public_keys")
    assert time.monotonic() - started < 5
    client.close()


def test_digest_pinning(tmp_path: Path) -> None:
    path = engine(tmp_path, OK)
    good = hashlib.sha256(Path(path).read_bytes()).hexdigest()
    with NativeClient(path, expected_sha256=good) as client:
        assert client.call("public_keys")["key_id"] == "ab"
    with pytest.raises(RuntimeError, match="digest mismatch"):
        NativeClient(path, expected_sha256="0" * 64)
    with pytest.raises(ValueError):
        NativeClient(path, expected_sha256="xyz")


def test_from_env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    path = engine(tmp_path, OK)
    monkeypatch.setenv("QAUTH_NATIVE_ENGINE", path)
    monkeypatch.setenv(
        "QAUTH_NATIVE_ENGINE_SHA256", hashlib.sha256(Path(path).read_bytes()).hexdigest()
    )
    with NativeClient.from_env() as client:
        assert client.call("public_keys")["key_id"] == "ab"
    monkeypatch.setenv("QAUTH_NATIVE_ENGINE_SHA256", "1" * 64)
    with pytest.raises(RuntimeError, match="digest mismatch"):
        NativeClient.from_env()
    monkeypatch.delenv("QAUTH_NATIVE_ENGINE")
    monkeypatch.delenv("QAUTH_NATIVE_ENGINE_SHA256")
    with pytest.raises(ValueError):
        NativeClient.from_env()


def test_env_is_passed_to_the_engine(tmp_path: Path) -> None:
    body = 'read line; echo "{\\"ok\\":true,\\"value\\":{\\"v\\":\\"$QAUTH_CLIENT_PROFILE\\"}}"'
    env = dict(os.environ, QAUTH_CLIENT_PROFILE="phone-7")
    with NativeClient(engine(tmp_path, body), env=env) as client:
        assert client.call("public_keys") == {"v": "phone-7"}
