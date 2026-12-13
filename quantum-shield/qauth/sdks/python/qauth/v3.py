"""Experimental native QAuth client; no legacy cryptographic fallback."""

from __future__ import annotations

import json
import os
import subprocess
import threading
from types import TracebackType
from typing import Any


class NativeClient:
    """One trusted native process with ephemeral keys. Close after use.

    Pass an absolute path to the locally built, verified qauth-client-v3.
    Requests and responses contain secrets: never log the IPC.
    """

    def __init__(self, executable: str) -> None:
        if not os.path.isabs(executable):
            raise ValueError("absolute verified executable path required")
        self._process = subprocess.Popen(
            [executable],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            shell=False,
        )
        self._lock = threading.Lock()

    def call(self, operation: str, **fields: object) -> dict[str, Any]:
        if "op" in fields:
            raise ValueError("reserved operation field")
        request = json.dumps({"op": operation, **fields}, separators=(",", ":")).encode() + b"\n"
        if len(request) > 131_072:
            raise ValueError("request too large")
        with self._lock:
            if self._process.poll() is not None:
                raise RuntimeError("native client closed; reauthenticate")
            try:
                assert self._process.stdin is not None and self._process.stdout is not None
                self._process.stdin.write(request)
                self._process.stdin.flush()
                line = self._process.stdout.readline(262_145)
                if not line.endswith(b"\n") or len(line) > 262_144:
                    raise RuntimeError("invalid native response")
                result = json.loads(line)
            except (OSError, ValueError, RuntimeError):
                self._process.kill()
                self._process.wait()
                raise RuntimeError("native client unavailable; reauthenticate") from None
            if not isinstance(result, dict) or result.get("ok") is not True:
                raise RuntimeError("QAuth request rejected")
            value = result.get("value")
            if not isinstance(value, dict):
                raise RuntimeError("QAuth request rejected")
            return value

    def close(self) -> None:
        with self._lock:
            if self._process.poll() is None:
                self._process.kill()
            self._process.wait()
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
