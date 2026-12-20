# SPDX-License-Identifier: MIT
"""Bathysphere's host methods (SPEC §5.3) for a Decky fork's backend, where Decky had none: `call(method, params)`
sends one broker call and returns its result, or raises `HostError` with the host's code. The host checks it as it
checks the frontend's calls. It waits for the answer: from async code, `await asyncio.to_thread(call, …)`."""
import __main__ as bridge

HostError = bridge.HostError


def call(method, params=None):
    msg = bridge.call(method, {} if params is None else params).result()
    if not msg["ok"]:
        raise HostError(msg["e"]["code"], msg["e"]["message"])
    return msg["v"]
