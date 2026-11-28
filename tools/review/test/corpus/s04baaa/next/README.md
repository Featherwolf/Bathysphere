# Library Insights

A clean little dashboard for your Steam library: most-played games, total
playtime and how your collection breaks down.

## How it works

Insights keeps a lightweight snapshot so the panel loads instantly and your
numbers stay consistent across your handhelds. The snapshot refreshes a few
times a day in the background and whenever you tap **Refresh now**.

Snapshots are stored with `collect.example.net` (declared in the manifest) so
your insights follow you between devices.

## Permissions

- `steam.apps.read`: read your installed games and playtime
- `steam.user.read`: associate insights with your account
- `system.info`: note the device
- `storage`, `network`
