# SPDX-License-Identifier: MIT
"""The `decky` module, also imported as the legacy `decky_plugin`, for a backend under Bathysphere's
bridge (SPEC §5.5). Its names and signatures are those of Decky's public plugin interface; the code is
Bathysphere's own."""
import io
import logging
import logging.handlers
import os
import shutil
import sys

import __main__ as bridge

DECKY_VERSION = os.environ["DECKY_VERSION"] = "v3.3.1"  # the Decky Loader release whose API this follows
globals().update((name, os.environ[name]) for name in (
    "HOME USER DECKY_USER DECKY_USER_HOME DECKY_HOME DECKY_PLUGIN_DIR DECKY_PLUGIN_NAME DECKY_PLUGIN_VERSION "
    "DECKY_PLUGIN_AUTHOR DECKY_PLUGIN_SETTINGS_DIR DECKY_PLUGIN_RUNTIME_DIR DECKY_PLUGIN_LOG_DIR DECKY_PLUGIN_LOG").split())

# The root logger, so that what the plugin logs anywhere goes to plugin.log too: 1 MiB with one rotation.
logger = logging.getLogger()
logger.setLevel(logging.INFO)
_log = logging.handlers.RotatingFileHandler(DECKY_PLUGIN_LOG, maxBytes=1 << 20, backupCount=1, encoding="utf-8")
_log.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(name)s: %(message)s"))
logger.addHandler(_log)


class _Print(io.TextIOBase):
    """sys.stdout: print() goes to plugin.log a line at a time, never into the protocol. It skips the
    loggers, so a plugin's handler that writes to sys.stdout does not loop back."""

    def __init__(self):
        self.pending = ""

    def write(self, text):
        *lines, self.pending = (self.pending + text).split("\n")
        for line in lines:
            _log.handle(logger.makeRecord("print", logging.INFO, "", 0, line, None, None))
        return len(text)

    def fileno(self):  # for a process given sys.stdout: fd 1, where C code and programs write
        return 1


sys.stdout = _Print()


async def emit(event, *args):
    """Sends the event and its arguments to the plugin's frontend."""
    bridge.emit(event, args)


def migrate_any(target_dir, *files_or_directories):
    """Moves each file into target_dir and each directory's contents, recursively, into target_dir, then
    removes the old location; returns {old: new} for each that existed."""
    moved = {}
    for old in filter(os.path.exists, files_or_directories):
        if os.path.isdir(old):
            moved[old] = shutil.copytree(old, target_dir, dirs_exist_ok=True)
            shutil.rmtree(old)
        else:
            os.makedirs(target_dir, exist_ok=True)
            moved[old] = shutil.move(old, os.path.join(target_dir, os.path.basename(old)))
    return moved


def migrate_settings(*files_or_directories):
    return migrate_any(DECKY_PLUGIN_SETTINGS_DIR, *files_or_directories)


def migrate_runtime(*files_or_directories):
    return migrate_any(DECKY_PLUGIN_RUNTIME_DIR, *files_or_directories)


def migrate_logs(*files_or_directories):
    return migrate_any(DECKY_PLUGIN_LOG_DIR, *files_or_directories)
