# Preset Commons

Community TDP and GPU presets for the game you are playing, tuned per device.

## What gets sent, and when

| when | request | data |
|---|---|---|
| you open a game page (at most once a day per game) | `GET /v1/presets` | the game's app id and a slug of your device model, e.g. `jupiter` |
| you tap **Share** on the confirm screen | `POST /v1/presets` | app id, device model slug, your current TDP (shown to you first) |

All requests go to `presets.example.org`. There is no account, install id or
analytics. Switch off **Online presets** to stop all network requests.

Presets from the server are checked (types and ranges) and only applied when you
tap **Apply**; nothing is applied automatically.

## Permissions

- `system.info`: device model, to pick presets for your hardware
- `system.performance`: apply a preset's TDP and GPU clock when you tap Apply
- `storage`: cache presets for 24 hours, remember the Online switch
- `network`: `presets.example.org`
