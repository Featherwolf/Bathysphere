# Security policy

## Reporting a vulnerability

Please report security problems privately, using GitHub's **"Report a vulnerability"** button on
this repository's Security tab. Do not open a public issue.

We aim to acknowledge reports within 7 days and to fix or mitigate confirmed issues within 90 days,
then publish an advisory. There is no bug bounty.

## In scope

- Escaping a plugin sandbox, or a plugin using a permission it was not granted.
- Bypassing catalog signature checks (TUF), revocation, or package verification.
- Anything that lets a web page, a Steam page or another local user drive `bathys-hostd`.
- Consent prompts that can be answered by anything other than the person at the device.
- The root helper running an action nobody approved or other than the one shown, an approval made without an
  administrator's password at the device, or an action type reaching beyond its reviewed paths.
- A plugin's Python backend leaving its sandbox, or reaching the network other than through `net.fetch`.
- Bathysphere's stand-ins for Decky's APIs letting a plugin do more than its manifest and consent allow.

## Out of scope

- What a plugin does within the permissions you granted it (report malicious plugins with the
  catalog's takedown process in `STORE-TERMS.md` instead).
- Attacks that need code already running as your user while Steam's debug port is open: that port
  gives any local program control of Steam by design (see `DISCLAIMER.md`).
