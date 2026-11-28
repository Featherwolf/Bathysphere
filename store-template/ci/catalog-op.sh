#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# catalog-op.sh <operation>     (run by with-published.sh, which sets CATALOG_DIR)
#
# The bathys-catalog commands the workflows run, with their inputs from the environment (never
# spliced into shell code) and checked here before bathys-catalog checks them again. KEYS_DIR is
# a directory made by keys.sh.
#
#   add-package   RELEASE_DIR (package.bpk), REVIEW_CHECK (check.json of the trusted review),
#                 APPROVED_BY, SOURCE_COMMIT, REPORT_TARGET, ROLLOUT (0-100), ALLOW_FINDINGS (true|false)
#   timestamp     (renews the snapshot too when it expires within 3 days)
#   resign        re-sign targets and plugins (their 90-day expiry), then snapshot and timestamp
#   rotate-plugins  make the key in KEYS_DIR/plugins.pem the `plugins` delegation's only key
#                 (bathys-catalog.json), then re-sign targets and plugins with it (KEY-CEREMONY.md)
#   rollout       ROLLOUT_ID, ROLLOUT_VERSION, ROLLOUT
#   revoke        REVOKE_KIND (plugin|provider), REVOKE_TARGET (plugin id or provider name),
#                 REVOKE_VERSIONS (semver range), REVOKE_REASON, REVOKE_ACTION (disable|uninstall)

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

op="${1:-}"
: "${CATALOG_DIR:?CATALOG_DIR is not set (run through with-published.sh)}"
: "${KEYS_DIR:?KEYS_DIR is not set (keys.sh)}"
id_re='^[a-z0-9]+(\.[a-z0-9-]+){2,}$'
# Text a maintainer types into a dispatch form: one line of printable characters.
text_ok() { [[ "$1" =~ ^[[:print:]]{1,$2}$ ]]; }
percent_ok() { [[ "$1" =~ ^(100|[1-9]?[0-9])$ ]]; }
# A semver version (§3.2), and a range that cannot be read as an option by bathys-catalog.
version_ok() { [[ "$1" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]] && [ ${#1} -le 64 ]; }
range_ok() { text_ok "$1" 128 && [[ "$1" != -* ]]; }

case "$op" in
  add-package)
    : "${RELEASE_DIR:?}" "${REVIEW_CHECK:?}" "${APPROVED_BY:?}" "${SOURCE_COMMIT:?}" "${REPORT_TARGET:?}"
    rollout="${ROLLOUT:-100}"
    percent_ok "$rollout" || die "ROLLOUT must be 0 to 100"
    text_ok "$APPROVED_BY" 64 || die "APPROVED_BY must be one line of at most 64 characters"
    is_hex40_or_64 "$SOURCE_COMMIT" || die "SOURCE_COMMIT must be a full commit id"
    extra=()
    case "${ALLOW_FINDINGS:-false}" in
      true) extra=(--allow-findings) ;;
      false) ;;
      *) die "ALLOW_FINDINGS must be true or false" ;;
    esac
    bathys_catalog add-package "$CATALOG_DIR" "$RELEASE_DIR/package.bpk" --review "$REVIEW_CHECK" \
      --approved-by "$APPROVED_BY" --source-commit "$SOURCE_COMMIT" --report-target "$REPORT_TARGET" \
      --rollout "$rollout" --keys "$KEYS_DIR" "${extra[@]}" ${CATALOG_NOW:+--now "$CATALOG_NOW"}
    ;;
  timestamp)
    bathys_catalog refresh-timestamp "$CATALOG_DIR" --keys "$KEYS_DIR" ${CATALOG_NOW:+--now "$CATALOG_NOW"}
    ;;
  resign)
    bathys_catalog sign "$CATALOG_DIR" --keys "$KEYS_DIR" --role targets --role plugins ${CATALOG_NOW:+--now "$CATALOG_NOW"}
    ;;
  rotate-plugins)
    need openssl jq od
    [ -f "$KEYS_DIR/plugins.pem" ] || die "KEYS_DIR has no plugins.pem (the new plugins key)"
    hex="$(openssl pkey -in "$KEYS_DIR/plugins.pem" -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')"
    [[ "$hex" =~ ^[0-9a-f]{64}$ ]] || die "plugins.pem is not an Ed25519 key"
    jq --arg h "$hex" '.plugins = {keys: [{keytype: "ed25519", keyval: {public: $h}, scheme: "ed25519"}], threshold: 1}' \
      "$CATALOG_DIR/bathys-catalog.json" >"$CATALOG_DIR/bathys-catalog.json.new"
    mv -- "$CATALOG_DIR/bathys-catalog.json.new" "$CATALOG_DIR/bathys-catalog.json"
    bathys_catalog sign "$CATALOG_DIR" --keys "$KEYS_DIR" --role targets --role plugins ${CATALOG_NOW:+--now "$CATALOG_NOW"}
    log "plugins delegation key is now $hex"
    ;;
  rollout)
    : "${ROLLOUT_ID:?}" "${ROLLOUT_VERSION:?}" "${ROLLOUT:?}"
    [[ "$ROLLOUT_ID" =~ $id_re ]] || die "not a plugin id"
    version_ok "$ROLLOUT_VERSION" || die "not a version"
    percent_ok "$ROLLOUT" || die "ROLLOUT must be 0 to 100"
    bathys_catalog rollout "$CATALOG_DIR" "$ROLLOUT_ID" "$ROLLOUT_VERSION" "$ROLLOUT" --keys "$KEYS_DIR" ${CATALOG_NOW:+--now "$CATALOG_NOW"}
    ;;
  revoke)
    : "${REVOKE_KIND:?}" "${REVOKE_TARGET:?}" "${REVOKE_VERSIONS:?}" "${REVOKE_REASON:?}"
    range_ok "$REVOKE_VERSIONS" || die "REVOKE_VERSIONS must be a semver range on one line"
    text_ok "$REVOKE_REASON" 300 || die "REVOKE_REASON must be one line of at most 300 characters (users see it)"
    case "$REVOKE_KIND" in
      plugin)
        [[ "$REVOKE_TARGET" =~ $id_re ]] || die "not a plugin id"
        action="${REVOKE_ACTION:-disable}"
        case "$action" in disable | uninstall) ;; *) die "REVOKE_ACTION must be disable or uninstall" ;; esac
        bathys_catalog revoke "$CATALOG_DIR" "$REVOKE_TARGET" --versions "$REVOKE_VERSIONS" \
          --reason "$REVOKE_REASON" --action "$action" --keys "$KEYS_DIR" ${CATALOG_NOW:+--now "$CATALOG_NOW"}
        ;;
      provider)
        # A Hw1 ProviderName (SPEC §11.5): reverse-DNS style or a plain name.
        [[ "$REVOKE_TARGET" =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$ ]] || die "not a provider name"
        bathys_catalog revoke "$CATALOG_DIR" --provider "$REVOKE_TARGET" --versions "$REVOKE_VERSIONS" \
          --reason "$REVOKE_REASON" --keys "$KEYS_DIR" ${CATALOG_NOW:+--now "$CATALOG_NOW"}
        ;;
      *) die "REVOKE_KIND must be plugin or provider" ;;
    esac
    ;;
  *) die "usage: catalog-op.sh add-package|timestamp|resign|rotate-plugins|rollout|revoke" ;;
esac
