# Finish Line

Adds a small "How long to beat" box to every game page:

- Main story / Main + extras / Completionist estimates
- Number of player submissions behind each estimate

Data comes from the community-run **BeatTimes** database (`api.example.com`).

## What gets sent where

When you open a game page, Finish Line requests
`https://api.example.com/v1/games/steam/<appid>` for that game's Steam app id,
and the game's cover image from the same host. Nothing else is sent: no account
info, no library list.

Results are cached on the device for 7 days (24 hours for games the database
doesn't know yet), so revisiting a page doesn't trigger another request.

## Permissions

- `storage`: cache and your display setting
- `network`: `api.example.com` only
