# SPDX-License-Identifier: MIT
"""The `helpers` functions Decky backends import, under Bathysphere's bridge (SPEC §5.5)."""
import os
import ssl


def get_ssl_context():
    """A context to pass to an HTTP client; hostd makes the connection and always verifies it (§5.4)."""
    return ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)


def get_user():
    return os.environ["DECKY_USER"]


def get_user_id():
    return os.getuid()
