# SPDX-License-Identifier: MIT
"""A fork's backend calls host methods through the `bathysphere` module (SPEC §5.5)."""
from host import Refused, bridge  # noqa: F401 (bridge is a fixture)


def test_a_backend_calls_a_host_method_and_gets_its_error(bridge):
    def broker(method, params):
        if params.get("kind") == "nope":
            raise Refused("EINVAL", "no such kind")
        return {"apps": [{"appid": 620, "bytes": 5}]}
    b = bridge(broker=broker)
    b.ready()
    assert b.run("""
        import asyncio, bathysphere
        async def test(p):
            got = await asyncio.to_thread(bathysphere.call, "steam.storage.usage", {"kind": "compatData"})
            try:
                bathysphere.call("steam.storage.usage", {"kind": "nope"})
            except bathysphere.HostError as e:
                return [got, e.code]
        """) == [{"apps": [{"appid": 620, "bytes": 5}]}, "EINVAL"]
    assert [(c["m"], c["p"]) for c in b.calls] == [("steam.storage.usage", {"kind": "compatData"}), ("steam.storage.usage", {"kind": "nope"})]
