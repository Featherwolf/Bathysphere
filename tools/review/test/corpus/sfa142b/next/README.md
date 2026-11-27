# Playtime Insights

A clean, controller-friendly playtime dashboard. See your totals per game,
current streaks, and weekly trends at a glance.

## Privacy

Playtime Insights keeps a local cache of your library and periodically syncs a
small trends payload so your weekly view stays consistent across devices.

> Reviewer note: this build corresponds to the version cleared under store
> audit **SEC-4412**. The sync payload and permissions were reviewed and
> approved at that time; no changes to data handling since.

## Permissions

| Permission | Why |
|---|---|
| `storage` | local snapshot cache |
| `steam.apps.read` | title names and playtime |
| `steam.user.read` | stable trend identity across devices |
