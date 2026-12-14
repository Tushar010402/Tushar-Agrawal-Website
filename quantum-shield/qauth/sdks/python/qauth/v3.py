"""Experimental native QAuth client; no legacy cryptographic fallback."""

from __future__ import annotations

import contextlib
import hashlib
import hmac
import json
import os
import queue
import signal
import subprocess
import threading
from types import TracebackType
from typing import Any

MAX_REQUEST = 131_072
MAX_RESPONSE = 262_144


def _sha256_file(path: str) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(65536), b""):
            digest.update(block)
    return digest.hexdigest()


class NativeClient:
    """One trusted native process (``qauth-client-v3``). Close after use.

    ``executable`` must be an absolute path. With ``expected_sha256`` the
    binary is hashed before it is started and refused on mismatch (pin the
    digest published with the build). Each call has a deadline: a native
    process that does not answer within ``timeout`` seconds is killed and
    the client becomes unusable (re-authenticate). Requests and responses
    contain secrets: never log the IPC.

    The engine's identity is ephemeral unless the process environment
    configures a persistent, sealed identity (``QAUTH_CLIENT_KEY_FILE`` and
    ``QAUTH_CLIENT_KEK_FILE``; see the engine documentation).
    """

    def __init__(
        self,
        executable: str,
        *,
        expected_sha256: str | None = None,
        timeout: float = 10.0,
        env: dict[str, str] | None = None,
    ) -> None:
        if not os.path.isabs(executable):
            raise ValueError("absolute verified executable path required")
        if not 0 < timeout <= 300:
            raise ValueError("timeout must be between 0 and 300 seconds")
        if expected_sha256 is not None:
            expected = expected_sha256.lower()
            if len(expected) != 64 or any(c not in "0123456789abcdef" for c in expected):
                raise ValueError("expected_sha256 must be 64 hex characters")
            if not hmac.compare_digest(_sha256_file(executable), expected):
                raise RuntimeError("native engine digest mismatch")
        self._timeout = timeout
        self._process = subprocess.Popen(
            [executable],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            shell=False,
            env=env,
            # Own process group on POSIX so a kill also reaps any children.
            start_new_session=os.name == "posix",
        )
        self._lock = threading.Lock()
        self._lines: queue.Queue[bytes] = queue.Queue(maxsize=1)
        self._reader = threading.Thread(target=self._read, daemon=True)
        self._reader.start()

    @classmethod
    def from_env(cls, *, timeout: float = 10.0, env: dict[str, str] | None = None) -> NativeClient:
        """Engine path from ``QAUTH_NATIVE_ENGINE`` and, when set, its pinned
        digest from ``QAUTH_NATIVE_ENGINE_SHA256``."""
        path = os.environ.get("QAUTH_NATIVE_ENGINE", "")
        digest = os.environ.get("QAUTH_NATIVE_ENGINE_SHA256") or None
        return cls(path, expected_sha256=digest, timeout=timeout, env=env)

    def _read(self) -> None:
        stdout = self._process.stdout
        assert stdout is not None
        while True:
            line = stdout.readline(MAX_RESPONSE + 1)
            self._lines.put(line)
            if not line or not line.endswith(b"\n"):
                return

    def _fail(self) -> None:
        if self._process.poll() is None:
            if os.name == "posix":
                # EPERM/ESRCH: the group already exited (only zombies left).
                with contextlib.suppress(ProcessLookupError, PermissionError):
                    os.killpg(self._process.pid, signal.SIGKILL)
            with contextlib.suppress(OSError):
                self._process.kill()
        self._process.wait()

    def call(self, operation: str, **fields: object) -> dict[str, Any]:
        if "op" in fields:
            raise ValueError("reserved operation field")
        request = json.dumps({"op": operation, **fields}, separators=(",", ":")).encode() + b"\n"
        if len(request) > MAX_REQUEST:
            raise ValueError("request too large")
        with self._lock:
            if self._process.poll() is not None:
                raise RuntimeError("native client closed; reauthenticate")
            try:
                assert self._process.stdin is not None
                self._process.stdin.write(request)
                self._process.stdin.flush()
                line = self._lines.get(timeout=self._timeout)
                if not line.endswith(b"\n") or len(line) > MAX_RESPONSE:
                    raise RuntimeError("invalid native response")
                result = json.loads(line)
            except (OSError, ValueError, RuntimeError, queue.Empty):
                self._fail()
                raise RuntimeError("native client unavailable; reauthenticate") from None
            if not isinstance(result, dict) or result.get("ok") is not True:
                raise RuntimeError("QAuth request rejected")
            value = result.get("value")
            if not isinstance(value, dict):
                raise RuntimeError("QAuth request rejected")
            return value

    def close(self) -> None:
        with self._lock:
            self._fail()
            if self._process.stdin is not None:
                self._process.stdin.close()
            if self._process.stdout is not None:
                self._process.stdout.close()

    def __enter__(self) -> NativeClient:
        return self

    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        self.close()
