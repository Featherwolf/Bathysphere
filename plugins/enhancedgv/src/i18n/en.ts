// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * English strings: the fallback for every other language and the source of truth for which keys
 * exist (`TranslationKey` is derived from this object). `{name}` is replaced by `t()`; a bare `{}`
 * is left for the host, which puts a locale-formatted `number` or `date` there (SPEC §6.2).
 */
export const en = {
  "common.loading": "Loading…",
  "common.back": "Back",

  // This game / match editor
  "settings.thisGame": "This game",
  "settings.openStoreView": "Open store view",
  "settings.shortcutLabel": "Shortcut",
  "settings.systemLabel": "System",
  "settings.systemUnknown": "Not detected",
  "settings.storePageLabel": "Store page",
  "settings.setByYou": " · set by you",
  "settings.viaProvider": " · via {provider}",
  "settings.notMatched": "Not matched",
  "settings.notCheckedYet": "Couldn't check yet; trying again in a minute",
  "settings.changeMatch": "Change match",
  "settings.matchToLabel": "Match to",
  "settings.matchToDesc": "A Steam app ID or store link, or igdb:ID / hasheous:ID for a game Steam doesn't sell.",
  "settings.saveMatch": "Save match",
  "settings.detectAgain": "Detect again",
  "settings.leaveUnmatched": "Leave unmatched",
  "settings.lookingUp": "Looking up…",
  "settings.lookupFailed": "Lookup failed",
  "settings.matchedTo": "Matched to {name} ({year})",
  "settings.matchedToVia": "Matched to {name} ({year}) · via {provider}",
  "settings.leftUnmatchedMsg":
    "Left unmatched, so the store panel stays empty for this game. Enter an ID to match it, or choose Detect again.",
  "settings.detecting": "Detecting…",
  "settings.couldNotSave": "Could not save: {error}",

  // Non-Steam games: artwork sources and keys
  "settings.nonSteamGames": "Non-Steam games",
  "settings.lookupEmulatedGamesDesc":
    "Details and a logo from Hasheous for games Steam doesn't sell, such as ROMs added with Steam ROM Manager; cover art and screenshots need your own IGDB account or a Hasheous key. Sends the game's name to hasheous.org, to api.igdb.com once you add an IGDB account, and a Switch game's name to perfectly-nintendo.com for its update history.",
  "settings.credentialsSaved": "Credentials saved.",
  "settings.couldNotEraseCredentials": "Could not erase credentials: {error}",
  "settings.credentialsErased":
    "Credentials erased: the ID, the secret and the cached access token are gone from this device. Regenerate the secret at dev.twitch.tv to revoke it everywhere.",
  "settings.sourceYourIgdb": "Your IGDB account",
  "settings.sourceHasheousApp": "The Hasheous IGDB proxy (your key)",
  "settings.sourceHasheousAppThenYours": "The Hasheous IGDB proxy (your key), then your IGDB account",
  "settings.sourceHasheous": "Hasheous (description and logo)",
  "settings.artworkFrom": "Artwork from",
  "settings.testing": "Testing…",
  "settings.testArtworkLookup": "Test artwork lookup",
  "settings.igdbAccountSaved": "IGDB account (saved)",
  "settings.useOwnIgdbAccount": "Use my own IGDB account",
  "settings.igdbHintSaved":
    "Saved credentials stay through updates. Uninstalling with \"remove data\" deletes them; otherwise press Remove credentials first if you want them off this device.",
  "settings.igdbHintAppKey":
    "Optional, and only a fallback: the Hasheous IGDB proxy already finds games on IGDB when it can tell their system. Your own account is used when it can't, or when Hasheous doesn't answer. They're free from dev.twitch.tv; the README has the steps.",
  "settings.igdbHintNone":
    "Optional. Without them you get Hasheous' description and logo. They're free from dev.twitch.tv; the README has the steps.",
  "settings.igdbClientId": "IGDB Client ID",
  "settings.igdbClientSecret": "IGDB Client Secret",
  "settings.igdbClientSecretDesc": "Stored encrypted on this device and sent only to id.twitch.tv.",
  "settings.saveCredentials": "Save credentials",
  "settings.removeCredentials": "Remove credentials",

  "hasheousKey.title": "Hasheous application key",
  "hasheousKey.titleSaved": "Hasheous application key (saved)",
  "hasheousKey.hint":
    "Optional. Hasheous gives keys only to registered applications. With one, covers and screenshots come through Hasheous' IGDB proxy without an IGDB account. It is sent only to hasheous.org.",
  "hasheousKey.label": "Application key",
  "hasheousKey.save": "Save key",
  "hasheousKey.remove": "Remove key",
  "hasheousKey.saved": "Key saved.",
  "hasheousKey.removed": "Key removed, with the IGDB data fetched through it.",
  "hasheousKey.removeFailed": "Could not remove the key: {error}",
  "hasheousKey.invalid": "That doesn't look like a Hasheous key (8 to 512 letters, digits or ._~+/=-).",

  // Language and game page
  "settings.language": "Language",
  "settings.languageDesc": "Menus and labels in EnhancedGV. Store content follows your Steam language.",
  "settings.gamePage": "Game page",
  "settings.chooseSections": "Choose sections",
  "sections.summary": "{shown} of {total} shown · {open} start expanded",
  "settings.l3Paused":
    "The store panel can't be shown inside Steam on this Steam version right now. It is shown in Bathysphere Home instead.",

  // Troubleshooting
  "settings.troubleshooting": "Troubleshooting",
  "settings.status": "Status",
  "settings.statusOk": "Working",
  "settings.statusWithError": "Working · the last game page had an error",
  "settings.lastError": "Last error",
  "settings.clearCacheButton": "Clear cached store data",
  "settings.clearedFiles": "Cleared {n} cached file(s)",
  "settings.clearFailed": "Failed to clear cache",
  "settings.showDiagnostics": "Show diagnostics",
  "settings.diagStoreLanguage": "Store language",
  "settings.diagFetch": "Fetch",
  "settings.diagData": "Data (details/reviews/news/deck)",
  "settings.diagLayers": "Layers",
  "settings.diagSource": "Source",
  "settings.patchNotesForVersion": "Patch notes for this version",

  "patchNotes.title": "EnhancedGV {ver} — patch notes",
  "patchNotes.couldntLoad": "Couldn't load patch notes.",
  "patchNotes.none": "No patch notes recorded for this version.",

  // Home page without a game
  "panel.noGame": "Open a game in Steam, or pick one of your recently played games.",
  "panel.recentGames": "Recently played",

  // Lookups for the match editor
  "lookup.badRef": "Enter a Steam app ID or URL, or igdb:<id> / hasheous:<id>.",
  "lookup.nonSteamOff": "Turn on Non-Steam games first.",
  "lookup.igdbNoAccess": "IGDB credentials not set.",
  "lookup.igdbNoGame": "No IGDB game with that id.",
  "lookup.igdbNoLink": "No IGDB game for that link.",
  "lookup.hasheousNoGame": "No Hasheous game with that id.",
  "lookup.noStoreData": "No store data for that ID ({error}).",

  // Store panel (game page)
  "store.title": "Store",
  "store.notMatchedYet":
    "This game isn't matched to a store page yet. To pick one, open Quick Access → EnhancedGV → This game → Change match, or this game's EnhancedGV page in Bathysphere Home.",
  "store.unavailable": "Store content unavailable ({why})",
  "store.checkFailed": "Couldn't check which store page this game has ({why}). Trying again in a minute.",
  "store.sectionFailed": "Couldn't load this section. Try again in a minute.",
  "store.viaProvider": "via {provider}",
  "store.viaProviderIgdb": "via {provider} + IGDB",
  "store.whatsThisAbout": "What's this game about?",
  "store.sectionAbout": "About this game",
  "store.sectionFeatures": "Features & details",
  "store.sectionDeck": "Steam Deck",
  "store.sectionReviews": "Reviews",
  "store.sectionNews": "Update history",
  "store.noStoreData": "no store data",
  "store.renderFailed": "Couldn't draw the store panel: {error}",

  "description.none": "No description available.",

  "features.developer": "Developer",
  "features.publisher": "Publisher",
  "features.released": "Released",
  "features.comingSoon": "{date} (Coming soon)",
  "features.platforms": "Platforms",
  "features.controller": "Controller",
  "features.fullSupport": "Full support",
  "features.partialSupport": "Partial support",
  "features.achievements": "Achievements",
  "features.metacritic": "Metacritic",
  "features.open": "Open",
  "features.price": "Price",
  "features.priceDiscount": "{price}  (-{discount}%)",
  "features.languages": "Languages",

  "deck.label": "Deck: {label}",
  "deck.none": "No Steam Deck compatibility report.",
  "deck.cat.0": "Unknown",
  "deck.cat.1": "Unsupported",
  "deck.cat.2": "Playable",
  "deck.cat.3": "Verified",
  // Steam's report sends a token per check and never localises it (verified: l=brazilian and
  // l=english answer the same tokens), so the plain words live here, keyed by the token's last part.
  "deck.note.DefaultControllerConfigFullyFunctional":
    "All functionality is accessible when using the default controller configuration",
  "deck.note.ControllerGlyphsMatchDeckDevice": "This game shows Steam Deck controller icons",
  "deck.note.ControllerGlyphsDoNotMatchDeckDevice":
    "This game sometimes shows mouse, keyboard, or non-Steam-Deck controller icons",
  "deck.note.InterfaceTextIsLegible": "In-game interface text is legible on Steam Deck",
  "deck.note.InterfaceTextIsNotLegible": "Some in-game text is small and may be difficult to read",
  "deck.note.DefaultConfigurationIsPerformant": "This game's default graphics configuration performs well on Steam Deck",
  "deck.note.TextInputDoesNotAutomaticallyInvokesKeyboard":
    "Entering some text requires manually invoking the on-screen keyboard",
  "deck.note.ExternalControllersNotSupportedPrimaryPlayer":
    "This game does not default to external Bluetooth/USB controllers on Deck, and may require manually switching the active controller via the Quick Access Menu",

  "reviews.recommended": "Recommended",
  "reviews.notRecommended": "Not recommended",
  "reviews.hoursPlayed": "{}h played",
  "reviews.onDeck": "on Deck",
  "reviews.onDeckHours": "{}h on Deck",
  "reviews.earlyAccess": "Early Access",
  "reviews.noText": "This review has no written text.",
  "reviews.helpfulOne": "1 person found this helpful",
  "reviews.helpfulMany": "{} people found this helpful",
  "reviews.readFullAction": "Read full review",
  "reviews.noScore": "No score",
  "reviews.pctOf": "{pct}% of {}",
  "reviews.all": "All Reviews:",
  "reviews.recent": "Recent Reviews:",
  "reviews.deckPlayers": "Steam Deck Players:",
  "reviews.langReviews": "{lang} Reviews:",
  "reviews.upCount": "{} up",
  "reviews.downCount": "{} down",
  "reviews.chipAll": "All",
  "reviews.chipPositive": "Positive",
  "reviews.chipNegative": "Negative",
  "reviews.chipDeck": "Steam Deck",
  "reviews.emptyFilter": "No reviews for this filter.",
  "reviews.none": "No reviews available.",

  // Steam store-API language names, for the "<Language> Reviews:" row.
  "lang.english": "English",
  "lang.german": "German",
  "lang.french": "French",
  "lang.italian": "Italian",
  "lang.koreana": "Korean",
  "lang.latam": "Spanish (Latin America)",
  "lang.spanish": "Spanish",
  "lang.schinese": "Chinese (Simplified)",
  "lang.tchinese": "Chinese (Traditional)",
  "lang.russian": "Russian",
  "lang.thai": "Thai",
  "lang.japanese": "Japanese",
  "lang.brazilian": "Portuguese (Brazil)",
  "lang.portuguese": "Portuguese",
  "lang.polish": "Polish",
  "lang.danish": "Danish",
  "lang.dutch": "Dutch",
  "lang.finnish": "Finnish",
  "lang.norwegian": "Norwegian",
  "lang.swedish": "Swedish",
  "lang.hungarian": "Hungarian",
  "lang.czech": "Czech",
  "lang.romanian": "Romanian",
  "lang.turkish": "Turkish",
  "lang.arabic": "Arabic",
  "lang.bulgarian": "Bulgarian",
  "lang.greek": "Greek",
  "lang.ukrainian": "Ukrainian",
  "lang.vietnamese": "Vietnamese",
  "lang.indonesian": "Indonesian",

  "news.none": "No recent updates.",
  "news.viewOnline": "View online",
  "news.stillLoading": "Still fetching the update history. It appears here when it arrives.",
  "news.readFullArticle": "Read the full article on {site}",

  "provider.hasheous": "Hasheous",
  "provider.igdb": "IGDB",
  "provider.steam": "Steam",
} as const;

export type TranslationKey = keyof typeof en;
