# SPDX-License-Identifier: MIT
"""`settings.SettingsManager` for a backend under Bathysphere's bridge (SPEC §5.5): a JSON object in
`<settings_directory>/<name>.json`, by default in the plugin's settings dir, read when it is made."""
import json
import os


class SettingsManager:
    def __init__(self, name, settings_directory=None):
        directory = settings_directory or os.environ["DECKY_PLUGIN_SETTINGS_DIR"]
        os.makedirs(directory, exist_ok=True)
        self.path = os.path.join(directory, f"{name}.json")
        self.read()

    def read(self):
        try:
            with open(self.path, encoding="utf-8") as f:
                self.settings = json.load(f)
        except (FileNotFoundError, ValueError):
            self.settings = {}

    def commit(self):
        """Writes the settings to a new file that replaces the old one, so a failed write loses nothing."""
        with open(f"{self.path}.tmp", "w", encoding="utf-8") as f:
            json.dump(self.settings, f, indent=4, ensure_ascii=False)
        os.replace(f"{self.path}.tmp", self.path)

    def getSetting(self, key, default=None):
        return self.settings.get(key, default)

    def setSetting(self, key, value):
        self.settings[key] = value
        self.commit()
