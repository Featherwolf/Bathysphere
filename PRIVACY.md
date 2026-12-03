# Privacy

Bathysphere collects no telemetry and has no analytics.

Network requests made by the host (`bathys-hostd`):
- the plugin catalog, from the catalog URL in your settings, when you browse, search, install or
  check for updates (automatic update checks can be turned off);
- requests a plugin makes, from its frontend or its backend, through the host's `net.fetch`, only to the
  hostnames that plugin declared and you approved at install time;
- images a plugin's UI shows from the hosts it declared under `media` (and Valve's media servers for
  `@steam-media`), while that UI is on screen.

No identifier is sent with catalog requests. Staged rollouts are decided on your device from a
random local value that never leaves it.

Remote access (the phone UI) is off by default. When you turn it on, the host listens on your local
network and accepts only devices you pair with a one-time code.

The catalog's review pipeline runs on the store's side, over a plugin's public source code only.
It never sees anything from your device.
