#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck source-path=SCRIPTDIR
#
# uninstall-helper.sh: remove Bathysphere's root helper with every approval (SPEC §2, §9.4, §12).
#
#   sudo bash uninstall-helper.sh [--help]
#
# Run it as root from the release folder. It stops and disables bathysphere-helper.socket and
# bathysphere-helper.service, then removes the socket and service units, /etc/pam.d/
# bathysphere-helper, /var/lib/bathysphere-helper/ with the helper, approvals.json and the
# runs.log files, the .bathys-new files an interrupted install-helper.sh left, and the socket
# /run/bathysphere-helper.sock, and reloads systemd. It runs only as root and only while systemd
# answers, refuses (changing nothing) when a folder on the way is not a real folder that only
# root can change, never follows a symbolic link, and removes only regular files root owns (the
# helper's folder: a folder root owns; the socket: a socket root owns). Anything else at those
# paths is left alone and listed. Killed at any point, it can simply be run again.
#
# Exit codes: 0 removed (or not installed), 1 failed or something is left, 2 usage.

bs_usage() {
	printf '%s\n' \
		"Usage: sudo bash uninstall-helper.sh [--help]" \
		"" \
		"Removes Bathysphere's root helper and every approval it holds. It needs root."
}

case $0 in */*) bs_self=$0 ;; *) bs_self=./$0 ;; esac
BS_SELF_DIR=$(CDPATH='' cd -P -- "${bs_self%/*}" 2>/dev/null && pwd -P && echo .) || BS_SELF_DIR=
BS_SELF_DIR=${BS_SELF_DIR%'
.'}
if [ -z "$BS_SELF_DIR" ] || [ ! -f "$BS_SELF_DIR/lib/common.sh" ]; then
	printf '%s\n' "Error: cannot find the files next to uninstall-helper.sh. Run it from the release folder: sudo bash uninstall-helper.sh" >&2
	exit 1
fi
# shellcheck source=lib/common.sh
. "$BS_SELF_DIR/lib/common.sh"

main() {
	for bs_a in "$@"; do
		case $bs_a in
		--help | -h)
			bs_usage
			exit 0
			;;
		*)
			printf 'Unknown option: %s\n\n' "$bs_a" | tr '\001-\011\013-\037\177' '?' >&2
			bs_usage >&2
			exit 2
			;;
		esac
	done
	bs_init
	umask 077
	bs_say "Bathysphere root helper uninstaller ($BS_VERSION)"
	bs_h_root uninstall-helper.sh
	bs_h_paths
	for bs_d in /var/lib /etc/systemd/system /etc/pam.d /run; do
		bs_h_safe "$bs_d" || bs_die 1 "$bs_d is not a folder only root can change (each folder on the way must be a real folder that root owns and only root can write to). Nothing was changed."
	done
	if ! bs_h_installed && ! bs_there "$BS_H_SOCK" && ! bs_there "$BS_H_LINK"; then
		bs_say "The root helper is not installed."
		exit 0
	fi
	bs_systemctl show-environment >/dev/null 2>&1 || bs_die 1 "systemd does not answer, so the helper cannot be stopped. Nothing was changed."
	bs_say "Stopping and removing the root helper..."
	BS_H_LEFT=
	bs_h_kind "$BS_H_DIR"
	bs_hu_dir=$BS_HK
	bs_h_remove
	case $bs_hu_dir in
	none) ;;
	d)
		bs_step
		rm -rf -- "$BS_H_DIR" || BS_H_LEFT="$BS_H_LEFT  ${BS_H_DIR#"$BS_SYSROOT"}$NL"
		;;
	*) BS_H_LEFT="$BS_H_LEFT  ${BS_H_DIR#"$BS_SYSROOT"}$NL" ;;
	esac
	bs_h_kind "$BS_H_SOCK"
	case $BS_HK in
	none) ;;
	s)
		bs_step
		rm -f -- "$BS_H_SOCK" || BS_H_LEFT="$BS_H_LEFT  ${BS_H_SOCK#"$BS_SYSROOT"}$NL"
		;;
	*) BS_H_LEFT="$BS_H_LEFT  ${BS_H_SOCK#"$BS_SYSROOT"}$NL" ;;
	esac
	if [ -n "$BS_H_LEFT" ]; then
		bs_say "The helper is stopped, but these paths were left alone: they hold a symbolic link, a folder or a file"
		bs_say "that root does not own, or could not be removed:"
		printf '%s' "$BS_H_LEFT"
		bs_die 1 "the root helper was not removed completely. Check the paths above, then run uninstall-helper.sh again."
	fi
	bs_say "The root helper is removed, with its approvals and its log."
	exit 0
}

main "$@"
