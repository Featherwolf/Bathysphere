# Changelog

## v0.22.0

- **EnhancedGV on Bathysphere.** The store panel is a Bathysphere game-page section: inside Steam's
  game page while Bathysphere's Steam layer is healthy, and on the game's page in Bathysphere Home
  otherwise. Quick Access and a per-game page in Home carry the settings and the match editor.
- **Your own Hasheous key, if you have one.** Bathysphere packages carry no keys, so the Hasheous
  IGDB proxy is used only with an application key you enter in Quick Access. Without one, emulated
  games get Hasheous' description and logo, and IGDB artwork comes with your own IGDB account.
- **Reviews and posts in the store view** open in place, with a Back button.
- **Look up emulated games, the IGDB secret and the Hasheous key are set in Bathysphere Home.**
  Inside Steam's Quick Access Bathysphere shows "Change this in Bathysphere Home" and "Enter this in
  Bathysphere Home" in their place. The saved IGDB Client ID stays in its field.
- **Empty is not broken.** No Deck report, no reviews or no news from Steam shows the section's
  empty state; only a request that failed says it couldn't load, and is tried again. A failed
  lookup of a shortcut says it couldn't check, and checks again a minute later.
- **Long store text is cut to what Bathysphere draws in one block** (images past the 50th and clips
  past the 10th are left out, very long text ends with "…"), and every value from a reply is
  bounded, so one odd reply can no longer leave a panel on its placeholder.
- **Scrolling through the library** fetches store data only for the page you stop on.
- **Updates come from the Bathysphere catalog.** The self-updater, the version list and the beta
  channel are gone.
- Matches and IGDB credentials saved by the Decky version are not carried over: matches are made
  again, and an IGDB account must be entered again.

## v0.21.1

- The Decky Loader release this port starts from.
