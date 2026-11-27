# Battery Details

Ported from the Decky plugin of the same name.

- Battery percentage and charging state
- Drain per hour, from a once-a-minute sample kept for 14 days on the device
- A charge limit slider (uses the host's charge limit control; no root, no sysfs writes)

Runs in the background so the history has no gaps. No network access.
