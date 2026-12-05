#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck source-path=SCRIPTDIR
#
# uninstall.sh: remove Bathysphere (SPEC §9.4).
#
#   bash uninstall.sh [--keep-data] [--dry-run] [--discard-artwork] [--help]
#
# It is in the release folder, and install.sh puts a copy in
# ~/.local/lib/bathysphere/share/bathysphere/installer/uninstall.sh for when the download is gone.
# Both work the same way: everything this script needs is read into memory before it removes
# anything, so it can delete its own installed copy.
#
# What it does, in order:
#   1. Reads the whole install manifest ($XDG_STATE_HOME/bathysphere/install-manifest.json). If
#      it cannot be decoded exactly, it changes nothing and exits 1.
#   2. Stops and disables bathysphere-hostd.service and waits until hostd and its plugin
#      sandboxes have exited.
#   3. Removes the Home shortcut with `bathys home remove` while that program still exists. If
#      Steam is running, Steam refuses the change: the script carries on with everything else,
#      then says how to remove the shortcut in Steam and exits 2. A shortcuts backup that was
#      there before Bathysphere is the user's and is never touched (bathys never writes over
#      anything at the backup path); a backup this run's `bathys home remove` makes is removed,
#      and so are the temporary files an interrupted `bathys home` left
#      (.shortcuts.vdf.bathys-tmp-*). A backup an earlier version moved aside
#      (<backup>.bathys-saved) is put back first.
#   4. Removes the recorded files (regular files and symbolic links only, never through a
#      symbolic link that leads outside your home folder, never below a recorded folder that was
#      replaced by a link), the debug flag Bathysphere made (unless Decky Loader is installed:
#      Decky needs it), and the temporary copies an interrupted install may have left. A
#      shortcuts.vdf goes only when it carries the "removeIf": "empty-steam-shortcuts" rule and
#      holds no shortcuts; a file with the "removeIf": "unchanged" rule (the shortcuts backup
#      `bathys home` made) only while its SHA-256 is still the recorded one; a file with any other
#      rule stays. When Steam's folder is a link to another drive, the debug flag and the
#      shortcuts files and folders Bathysphere makes in it are the only paths outside the home
#      folder that it touches.
#   5. Removes $XDG_DATA_HOME/bathysphere and $XDG_CACHE_HOME/bathysphere with everything in
#      them (never following links; read-only plugin folders are made writable first),
#      $XDG_RUNTIME_DIR/bathysphere, and any staging folder an interrupted run left.
#   6. Removes the recorded folders, deepest first, only when they are empty (rmdir).
#   7. Removes $XDG_STATE_HOME/bathysphere last, because it holds the manifest: when install.sh
#      made its parents too, the topmost of them that holds nothing else is renamed to the
#      staging name and removed from there. --keep-data keeps the data, state and cache folders.
#   8. Runs the bathys-verify-clean checks and prints the result. While the root helper is
#      installed (install-helper.sh), it says so: that one is removed apart, with root.
# Killed at any point, it can simply be run again: until the manifest is gone, every recorded
# path is still known, and after that only the staging folder (a fixed name) can be left.
# It refuses entries outside your home and runtime folders, relative ones and ones with . or ..
# in them. It never touches ~/bathysphere-reports (nor the folder it links to). It refuses to run
# when XDG_RUNTIME_DIR is not the user's private runtime folder. --dry-run prints what would
# happen and changes nothing.
#
# Exit codes: 0 removed, nothing left; 1 failed or something is left; 2 everything else is
# removed but the Home shortcut is still in Steam (Steam was running, or the bathys program was
# missing); 3 usage error.

bs_usage() {
	printf '%s\n' \
		"Usage: bash uninstall.sh [--keep-data] [--dry-run] [--discard-artwork] [--help]" \
		"" \
		"Removes Bathysphere and everything it made. No password needed." \
		"" \
		"  --keep-data        keep your plugins, their data and Bathysphere's settings" \
		"  --dry-run          only show what would be removed; change nothing" \
		"  --discard-artwork  remove the data even though a plugin changed artwork in Steam" \
		"                     (the saved original images are deleted with it)" \
		"  --help             show this help" \
		"" \
		"Your reports in ~/bathysphere-reports are never removed."
}

case $0 in */*) bs_self=$0 ;; *) bs_self=./$0 ;; esac
BS_SELF_DIR=$(CDPATH='' cd -P -- "${bs_self%/*}" 2>/dev/null && pwd -P && echo .) || BS_SELF_DIR=
BS_SELF_DIR=${BS_SELF_DIR%'
.'}
if [ -z "$BS_SELF_DIR" ] || [ ! -f "$BS_SELF_DIR/lib/common.sh" ] || [ ! -f "$BS_SELF_DIR/lib/verify.sh" ]; then
	printf '%s\n' "Error: cannot find the files next to uninstall.sh (lib/). Run it from the release folder: bash uninstall.sh" >&2
	exit 1
fi
# shellcheck source=lib/common.sh
. "$BS_SELF_DIR/lib/common.sh"
# shellcheck source=lib/verify.sh
. "$BS_SELF_DIR/lib/verify.sh"

bs_u_fail() {
	BS_U_FAILS=$((BS_U_FAILS + 1))
	printf '  %s\n' "$*"
}

bs_u_note() {
	printf '  %s\n' "$*"
}

# ---------------------------------------------------------------------------------------------
# Planning (read-only)
# ---------------------------------------------------------------------------------------------

bs_u_artwork() {
	BS_U_ART=
	for bs_l in "$BS_DATA"/plugin-data/*/artwork-backup/ledger.json; do
		[ -f "$bs_l" ] || continue
		bs_n=$(bs_awk ledger <"$bs_l")
		case $bs_n in
		0) ;;
		*)
			bs_tilde "${bs_l%/artwork-backup/ledger.json}"
			BS_U_ART="$BS_U_ART  $BS_T$NL"
			;;
		esac
	done
}

# The shortcuts files, and the backups that are there before `bathys home remove` runs (a
# recorded one is Bathysphere's and is removed by its entry's rule with the other files; one that
# is not recorded is the user's and stays). Called through bs_each_steam_root.
# shellcheck disable=SC2317
bs_u_sc_root() {
	for bs_v in "$1"/userdata/*/config/shortcuts.vdf; do
		[ -f "$bs_v" ] || continue
		if bs_vdf_has "$bs_v" 1; then
			BS_U_SC_FOUND=1
		fi
		bs_b="$bs_v$BS_BACKUP_SUFFIX"
		if bs_plain "$bs_b" && bs_there "$bs_b"; then
			BS_U_BK_BEFORE="$BS_U_BK_BEFORE$bs_b$NL"
		fi
	done
}

# Backups that this run's `bathys home remove` made are removed. Called through
# bs_each_steam_root.
# shellcheck disable=SC2317
bs_u_bk_root() {
	for bs_v in "$1"/userdata/*/config/shortcuts.vdf; do
		bs_b="$bs_v$BS_BACKUP_SUFFIX"
		bs_plain "$bs_b" || continue
		if [ ! -f "$bs_b" ] || [ -L "$bs_b" ]; then
			continue
		fi
		case "$NL$BS_U_BK_BEFORE" in *"$NL$bs_b$NL"*) continue ;; esac
		bs_step
		rm -f -- "$bs_b"
	done
}

# Temporary files of an interrupted `bathys home add|remove` (no Bathysphere program runs now).
# Called through bs_each_steam_root.
# shellcheck disable=SC2317
bs_u_tmp_root() {
	bs_steam_tmps bs_u_tmp_rm "$1"
}

# shellcheck disable=SC2317
bs_u_tmp_rm() {
	bs_step
	rm -f -- "$1" || bs_u_fail "$1: could not be removed"
}

bs_u_plan() {
	bs_find_linkdirs
	BS_U_FILES=
	BS_U_DIRS=
	BS_U_NFILES=0
	BS_U_NDIRS=0
	BS_U_REFUSED=
	BS_U_UNKNOWN=
	BS_U_HAS_SC=0
	bs_i=1
	bs_k=
	bs_d=
	bs_p=
	while [ "$bs_i" -le "$M_N" ]; do
		eval "bs_k=\$M_K$bs_i"
		eval "bs_d=\${M_D$bs_i-}"
		case $bs_k in
		shortcut) BS_U_HAS_SC=1 ;;
		unknown) BS_U_UNKNOWN="$BS_U_UNKNOWN  $bs_d$NL" ;;
		*)
			eval "bs_p=\$M_P$bs_i"
			if ! bs_entry_check "$bs_p"; then
				BS_U_REFUSED="$BS_U_REFUSED  $bs_d: $BS_EC$NL"
			elif [ "$bs_k" = dir ] || { [ "$bs_k" = path ] && [ "$BS_EC" = ok ] && [ -d "$BS_ER" ] && [ ! -L "$BS_ER" ]; }; then
				bs_n=0
				bs_t=$bs_p
				while :; do
					case $bs_t in */*) bs_t=${bs_t#*/} bs_n=$((bs_n + 1)) ;; *) break ;; esac
				done
				BS_U_DIRS="$BS_U_DIRS$bs_n $bs_i$NL"
				BS_U_NDIRS=$((BS_U_NDIRS + 1))
			else
				BS_U_FILES="$BS_U_FILES $bs_i"
				BS_U_NFILES=$((BS_U_NFILES + 1))
			fi
			;;
		esac
		bs_i=$((bs_i + 1))
	done
	BS_U_DIRS_ORDER=
	if [ -n "$BS_U_DIRS" ]; then
		BS_U_DIRS_ORDER=$(printf '%s' "$BS_U_DIRS" | sort -rn | cut -d' ' -f2)
	fi
	BS_U_UNIT_OURS=0
	if bs_recorded "$BS_UNIT" || bs_recorded "$BS_WANTS_LINK"; then
		BS_U_UNIT_OURS=1
	fi
	BS_U_SC_FOUND=0
	BS_U_BK_BEFORE=
	bs_each_steam_root bs_u_sc_root
	BS_U_SC_NEEDED=0
	if [ "$BS_U_HAS_SC" = 1 ] || [ "$BS_U_SC_FOUND" = 1 ]; then
		BS_U_SC_NEEDED=1
	fi
}

bs_u_list() {
	for bs_i in $1; do
		eval "bs_d=\${M_D$bs_i-}"
		printf '  %s\n' "$bs_d"
	done
}

bs_u_dry_run() {
	bs_say "Dry run: nothing is changed."
	if [ "$BS_U_UNIT_OURS" = 1 ]; then
		bs_say "Would stop and disable $BS_UNIT_NAME."
	fi
	bs_procs "bathys-hostd bathys-sandbox"
	if [ -n "$BS_PIDS" ]; then
		bs_say "Would wait for these Bathysphere processes to stop: $BS_PIDS"
	fi
	if [ "$BS_U_SC_NEEDED" = 1 ]; then
		bs_say "Would remove the \"Bathysphere\" shortcut from Steam (bathys home remove)."
	fi
	if [ -n "$BS_U_FILES" ]; then
		bs_say "Would remove these files:"
		bs_u_list "$BS_U_FILES"
	fi
	if [ "$BS_OPT_KEEP" = 1 ]; then
		bs_say "Would keep your data (--keep-data):"
	else
		bs_say "Would remove these folders with everything in them:"
	fi
	for bs_x in "$BS_DATA" "$BS_STATE" "$BS_CACHE"; do
		if bs_there "$bs_x"; then
			bs_tilde "$bs_x"
			printf '  %s\n' "$BS_T"
		fi
	done
	if [ "$BS_OPT_KEEP" = 1 ]; then
		bs_say "Would remove these folders with everything in them:"
	fi
	if [ -n "$BS_RUNTIME" ] && bs_there "$BS_RUNTIME"; then
		bs_tilde "$BS_RUNTIME"
		printf '  %s\n' "$BS_T"
	fi
	if [ -n "$BS_U_DIRS_ORDER" ]; then
		bs_say "Would remove these folders if they are empty:"
		bs_u_list "$BS_U_DIRS_ORDER"
	fi
	if [ -n "$BS_U_REFUSED" ]; then
		bs_say "Would leave these alone (the install manifest lists them, but they are not safe to touch):"
		printf '%s' "$BS_U_REFUSED"
	fi
	if bs_there "$BS_REPORTS"; then
		bs_say "Would keep ~/bathysphere-reports (reports are never removed)."
	fi
}

# ---------------------------------------------------------------------------------------------
# Doing it
# ---------------------------------------------------------------------------------------------

bs_u_kill() {
	# $1 names, $2 tenths of seconds to wait before signalling
	bs_wait_gone "$1" "$2" && return 0
	bs_step
	# shellcheck disable=SC2086
	kill -TERM $BS_PIDS 2>/dev/null
	bs_wait_gone "$1" 50 && return 0
	# shellcheck disable=SC2086
	kill -KILL $BS_PIDS 2>/dev/null
	bs_wait_gone "$1" 20
}

bs_u_stop() {
	if [ "$BS_U_UNIT_OURS" = 1 ] && [ "$BS_SD" = 1 ]; then
		bs_say "Stopping the Bathysphere service..."
		bs_step
		bs_sysd stop "$BS_UNIT_NAME" >/dev/null 2>&1 || :
		bs_step
		bs_sysd disable "$BS_UNIT_NAME" >/dev/null 2>&1 || :
	elif [ "$BS_U_UNIT_OURS" = 1 ]; then
		bs_say "systemd did not answer, so the service could not be stopped through it."
		bs_say "Its files are removed anyway. In your desktop session, run: systemctl --user daemon-reload"
	fi
	if ! bs_u_kill bathys-hostd 100; then
		bs_die 1 "Bathysphere's service (bathys-hostd, process ids $BS_PIDS) does not stop. Nothing else was removed. Restart your device and run uninstall.sh again."
	fi
	if ! bs_u_kill bathys-sandbox 30; then
		bs_die 1 "Bathysphere's plugin sandboxes (process ids $BS_PIDS) do not stop. Nothing else was removed. Restart your device and run uninstall.sh again."
	fi
}

bs_u_home() {
	BS_U_SC_LEFT=0
	BS_U_SC_WHY=
	[ "$BS_U_SC_NEEDED" = 1 ] || return 0
	if [ ! -x "$BS_PREFIX/bin/bathys" ]; then
		BS_U_SC_LEFT=1
		BS_U_SC_WHY=missing
		return 0
	fi
	bs_say "Removing the \"Bathysphere\" shortcut from Steam..."
	bs_step
	bs_out=$("$BS_PREFIX/bin/bathys" home remove 2>&1)
	bs_rc=$?
	case $bs_rc in
	0) ;;
	4)
		BS_U_SC_LEFT=1
		BS_U_SC_WHY=steam
		;;
	*)
		BS_U_SC_LEFT=1
		BS_U_SC_WHY=failed
		printf '%s\n' "$bs_out" | tr '\001-\011\013-\037\177' '?' | sed 's/^/  /'
		;;
	esac
	# `bathys home remove` saves shortcuts.vdf as shortcuts.vdf.bathysphere-backup before it
	# changes it. A copy that this run made is removed; one that was there before is kept.
	bs_each_steam_root bs_u_bk_root
}

bs_u_files() {
	BS_EC_LASTP=
	BS_U_FLAG_KEPT=0
	for bs_i in $BS_U_FILES; do
		eval "bs_p=\$M_P$bs_i"
		eval "bs_d=\${M_D$bs_i-}"
		bs_entry_check "$bs_p" || continue
		[ "$BS_EC" = ok ] || continue
		if [ "${bs_p##*/}" = "$BS_FLAG_NAME" ] && bs_there "$BS_ER" && bs_decky; then
			BS_U_FLAG_KEPT=1
			continue
		fi
		bs_h=
		eval "bs_x=\${M_X$bs_i-}"
		eval "bs_h=\${M_H$bs_i-}"
		if [ -n "$bs_x" ] || [ "${bs_p##*/}" = shortcuts.vdf ]; then
			case $bs_x in
			"$BS_VDF_MARK")
				# Steam's shortcuts file goes only when Bathysphere created it and it holds no
				# shortcuts (the user may have added some since).
				if bs_there "$BS_ER" && ! bs_vdf_empty "$BS_ER"; then
					bs_u_note "$bs_d: Bathysphere made this Steam shortcuts file, but it now holds your shortcuts, so it stays"
					continue
				fi
				;;
			"$BS_UNCHANGED_MARK")
				# A file Bathysphere wrote (the shortcuts backup) goes only as it was written.
				if bs_there "$BS_ER" && ! bs_unchanged "$BS_ER" "$bs_h"; then
					bs_u_note "$bs_d: Bathysphere made this file, but it was changed since, so it stays"
					continue
				fi
				;;
			*)
				bs_there "$BS_ER" && bs_u_note "$bs_d: the install record has no rule to remove it, so it was left alone"
				continue
				;;
			esac
		fi
		if [ -L "$BS_ER" ] || [ -f "$BS_ER" ]; then
			bs_step
			rm -f -- "$BS_ER" || bs_u_fail "$bs_d: could not be removed"
		elif [ -d "$BS_ER" ]; then
			bs_u_note "$bs_d: is recorded as a file but is a folder, so it was left alone"
		elif [ -e "$BS_ER" ]; then
			bs_u_note "$bs_d: is not a regular file, so it was left alone"
		fi
		bs_tmpname "$BS_ER"
		if [ -L "$BS_TN" ] || [ -f "$BS_TN" ]; then
			rm -f -- "$BS_TN" || bs_u_fail "$BS_TN: could not be removed"
		fi
	done
}

bs_u_dirs() {
	BS_EC_LASTP=
	for bs_i in $BS_U_DIRS_ORDER; do
		eval "bs_p=\$M_P$bs_i"
		eval "bs_d=\${M_D$bs_i-}"
		bs_entry_check "$bs_p" || continue
		[ "$BS_EC" = ok ] || continue
		BS_EC_LASTP=
		if [ -L "$BS_ER" ]; then
			bs_u_note "$bs_d: was replaced by a symbolic link; left alone"
			continue
		fi
		if [ ! -d "$BS_ER" ]; then
			if [ -e "$BS_ER" ]; then
				bs_u_note "$bs_d: is not a folder any more; left alone"
			fi
			continue
		fi
		bs_step
		rmdir -- "$BS_ER" 2>/dev/null && continue
		if bs_dir_empty "$BS_ER"; then
			bs_u_fail "$bs_d: could not be removed"
		else
			case $bs_p in "$BS_PREFIX" | "$BS_PREFIX"/* | "$BS_RUNTIME" | "$BS_RUNTIME"/*)
				bs_u_fail "$bs_d: still holds files that Bathysphere did not record, so it was left alone"
				;;
			esac
		fi
	done
}

# Remove one of Bathysphere's own folders with everything in it, after the safety checks.
bs_u_tree() {
	bs_there "$1" || return 0
	bs_tilde "$1"
	bs_tt=$BS_T
	case $1 in "$BS_HOME" | "$BS_HOME_REAL")
		bs_u_fail "$bs_tt: is your home folder; left alone"
		return 0
		;;
	esac
	case "$BS_REPORTS/" in "$1"/*)
		bs_u_fail "$bs_tt: holds ~/bathysphere-reports; left alone"
		return 0
		;;
	esac
	case $1 in "$BS_REPORTS" | "$BS_REPORTS"/* | "$BS_REPORTS_REAL" | "$BS_REPORTS_REAL"/*)
		bs_u_fail "$bs_tt: is in ~/bathysphere-reports; left alone"
		return 0
		;;
	esac
	if ! bs_inside "$1"; then
		bs_u_fail "$bs_tt: is outside your home folder; left alone"
		return 0
	fi
	if bs_realdir "${1%/*}"; then
		case $BS_RD in
		"$BS_HOME_REAL" | "$BS_HOME_REAL"/* | "$BS_RUN_REAL" | "$BS_RUN_REAL"/*) ;;
		*)
			bs_u_fail "$bs_tt: its folder leads outside your home folder through a symbolic link; left alone"
			return 0
			;;
		esac
		case $BS_RD/${1##*/} in "$BS_REPORTS_REAL" | "$BS_REPORTS_REAL"/*)
			bs_u_fail "$bs_tt: is in ~/bathysphere-reports; left alone"
			return 0
			;;
		esac
	fi
	bs_step
	bs_rmtree "$1" || bs_u_fail "$bs_tt: could not be removed completely"
}

bs_u_staging() {
	bs_sd=${BS_STATE%/*}
	while :; do
		if [ -d "$bs_sd/$BS_STAGE_NAME" ] && [ ! -L "$bs_sd/$BS_STAGE_NAME" ]; then
			bs_u_tree "$bs_sd/$BS_STAGE_NAME"
		fi
		case $bs_sd in "$BS_HOME" | "$BS_HOME_REAL" | /) break ;; esac
		bs_sd=${bs_sd%/*}
		[ -n "$bs_sd" ] || break
	done
}

# The state folder goes last: it holds the install manifest. If install.sh made its parent
# folders, the topmost one that holds nothing else is moved to the staging name (one rename, a
# name every script knows) and removed from there, so an interrupted uninstall never leaves a
# folder that no record mentions.
bs_u_state() {
	bs_there "$BS_STATE" || return 0
	bs_top=
	bs_d=${BS_STATE%/*}
	bs_c=${BS_STATE##*/}
	while :; do
		case $bs_d in "$BS_HOME" | "$BS_HOME_REAL" | /) break ;; esac
		bs_recorded "$bs_d" || break
		if [ ! -d "$bs_d" ] || [ -L "$bs_d" ]; then
			break
		fi
		bs_only=1
		for bs_e in "$bs_d"/* "$bs_d"/.[!.]* "$bs_d"/..?*; do
			if bs_there "$bs_e" && [ "$bs_e" != "$bs_d/$bs_c" ]; then
				bs_only=0
			fi
		done
		[ "$bs_only" = 1 ] || break
		bs_top=$bs_d
		bs_c=${bs_d##*/}
		bs_d=${bs_d%/*}
	done
	if [ -z "$bs_top" ]; then
		bs_u_tree "$BS_STATE"
		return 0
	fi
	bs_stage="${bs_top%/*}/$BS_STAGE_NAME"
	if bs_there "$bs_stage" || ! bs_entry_check "$bs_top" || [ "$BS_EC" != ok ]; then
		bs_u_tree "$BS_STATE"
		return 0
	fi
	bs_step
	if mv -- "$bs_top" "$bs_stage"; then
		bs_step
		bs_rmtree "$bs_stage" || bs_u_fail "$bs_stage: could not be removed completely"
	else
		bs_u_tree "$BS_STATE"
	fi
}

bs_u_shortcut_help() {
	bs_say ""
	case $BS_U_SC_WHY in
	steam) bs_say "Steam is running, so the \"Bathysphere\" shortcut is still in your Steam library." ;;
	missing) bs_say "The bathys program was already gone, so the \"Bathysphere\" shortcut may still be in your Steam library." ;;
	*) bs_say "The \"Bathysphere\" shortcut could not be removed, so it is still in your Steam library." ;;
	esac
	bs_say "Everything else is removed. To remove the shortcut in Steam:"
	bs_say "  1. Open your Steam library and find \"Bathysphere\"."
	bs_say "  2. Open its menu (the gear, or right-click), choose Manage, then \"Remove non-Steam game from your library\"."
}

main() {
	BS_OPT_KEEP=0
	BS_OPT_DRY=0
	BS_OPT_ART=0
	for bs_a in "$@"; do
		case $bs_a in
		--help | -h)
			bs_usage
			exit 0
			;;
		--keep-data) BS_OPT_KEEP=1 ;;
		--dry-run) BS_OPT_DRY=1 ;;
		--discard-artwork) BS_OPT_ART=1 ;;
		*)
			printf 'Unknown option: %s\n\n' "$bs_a" | tr '\001-\011\013-\037\177' '?' >&2
			bs_usage >&2
			exit 3
			;;
		esac
	done
	bs_init
	umask 077
	BS_U_FAILS=0
	bs_say "Bathysphere uninstaller ($BS_VERSION)"
	bs_env
	bs_systemd_probe
	bs_check_manager_env
	bs_manifest_load "$BS_MANIFEST"
	bs_rc=$?
	bs_tilde "$BS_MANIFEST"
	if [ "$bs_rc" != 0 ]; then
		bs_die 1 "The install record $BS_T cannot be read exactly ($BS_M_ERR). Nothing was changed. Ask for help, and send that file along."
	fi
	if [ "$BS_M_EXISTS" = 0 ]; then
		bs_say "There is no install record ($BS_T). Only Bathysphere's data folders are checked."
	fi
	F_N=0
	if [ -f "$BS_STATE/steam/debug-flag.json" ] && [ ! -L "$BS_STATE/steam/debug-flag.json" ]; then
		if bs_fr=$(bs_awk flagrecord <"$BS_STATE/steam/debug-flag.json" 2>/dev/null); then
			eval "$bs_fr"
		fi
	fi
	BS_U_FP=$(bs_reports_fp)
	if [ "$BS_OPT_KEEP" = 0 ] && [ "$BS_OPT_ART" = 0 ]; then
		bs_u_artwork
		if [ -n "$BS_U_ART" ]; then
			bs_say "A plugin changed artwork in your Steam library. Bathysphere saved your original images here:"
			printf '%s' "$BS_U_ART"
			bs_say "Removing Bathysphere's data would delete them. Nothing was changed. You can:"
			bs_say "  - undo the artwork in that plugin first, then run uninstall.sh again, or"
			bs_say "  - keep the data:            bash uninstall.sh --keep-data"
			bs_say "  - delete the images anyway: bash uninstall.sh --discard-artwork"
			exit 1
		fi
	fi
	# A shortcuts backup that an interrupted run moved aside goes back first.
	if [ "$BS_OPT_DRY" = 0 ]; then
		bs_each_steam_root bs_saved_restore_root
	fi
	bs_u_plan
	if [ "$BS_OPT_DRY" = 1 ]; then
		bs_u_dry_run
		exit 0
	fi

	bs_u_stop
	bs_u_home
	bs_each_steam_root bs_u_tmp_root
	if [ "$BS_U_NFILES" -gt 0 ]; then
		bs_say "Removing the files Bathysphere made..."
	fi
	bs_u_files
	if [ "$BS_OPT_KEEP" = 1 ]; then
		bs_say "Keeping your data (--keep-data)."
	else
		bs_say "Removing Bathysphere's data, settings and cache..."
		bs_u_tree "$BS_DATA"
		bs_u_tree "$BS_CACHE"
	fi
	if [ -n "$BS_RUNTIME" ]; then
		bs_u_tree "$BS_RUNTIME"
	fi
	bs_u_staging
	bs_u_dirs
	if [ "$BS_OPT_KEEP" = 0 ]; then
		bs_u_state
		bs_u_dirs
	fi
	if [ "$BS_SD" = 1 ] && [ "$BS_U_UNIT_OURS" = 1 ]; then
		bs_step
		bs_sysd daemon-reload >/dev/null 2>&1 || :
		bs_sysd reset-failed "$BS_UNIT_NAME" >/dev/null 2>&1 || :
	fi
	if [ -n "$BS_U_UNKNOWN" ]; then
		bs_say "The install record had entries this version does not know. They were left alone:"
		printf '%s' "$BS_U_UNKNOWN"
	fi
	if [ -n "$BS_U_REFUSED" ]; then
		bs_say "The install record listed paths that are not safe to touch. They were left alone:"
		printf '%s' "$BS_U_REFUSED"
	fi
	if [ "$BS_U_FLAG_KEPT" = 1 ]; then
		bs_say "Kept Steam's debug flag, because Decky Loader is installed and uses it."
	fi
	if [ "$(bs_reports_fp)" != "$BS_U_FP" ]; then
		bs_u_fail "$BS_TILDE/bathysphere-reports changed while uninstalling. Check it."
	fi

	bs_say ""
	bs_say "Checking what is left..."
	BS_VC_STRICT=1
	[ "$BS_OPT_KEEP" = 0 ] || BS_VC_STRICT=0
	bs_verify "$BS_VC_STRICT"
	bs_verify_print text
	if bs_h_installed; then
		bs_say ""
		bs_say "The root helper is still installed. It is removed apart, with root: in the release folder, run"
		bs_say "  sudo bash uninstall-helper.sh"
	fi
	# What counts is whether a Bathysphere shortcut is still in a shortcuts file (say, Steam
	# refused, but the entry was gone already).
	if [ "$BS_VC_FAIL" -gt "$BS_VC_FAIL_NOSC" ]; then
		BS_U_SC_LEFT=1
	else
		BS_U_SC_LEFT=0
	fi
	if [ "$BS_U_SC_LEFT" = 1 ]; then
		bs_u_shortcut_help
	fi
	if [ "$BS_U_FAILS" -gt 0 ] || [ "$BS_VC_FAIL_NOSC" -gt 0 ]; then
		bs_say ""
		bs_say "Bathysphere was not removed completely. See the list above."
		exit 1
	fi
	if [ "$BS_U_SC_LEFT" = 1 ]; then
		exit 2
	fi
	bs_say ""
	bs_say "Bathysphere is removed."
	exit 0
}

main "$@"
