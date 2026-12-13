# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck shell=sh
#
# lib/common.sh: code shared by install.sh, uninstall.sh and bathys-verify-clean. Sourced,
# never run. The caller sets BS_SELF_DIR (the absolute folder of the running script, which
# holds lib/) before sourcing it, then calls bs_init.
#
# Written for POSIX sh; it must work in dash and bash. No arrays, no `local` (function
# variables carry a prefix instead), no here-documents (bash may back them with temporary files
# outside $HOME), no `test -O` and friends. Every path is quoted; text read from files
# (manifest entries, Steam's files) is data and is never evaluated, except the single-quoted
# assignments that lib/manifest.awk prints for eval.
#
# Most variables set here are read by the scripts that source this file, which shellcheck
# cannot see when it checks this file alone.
# shellcheck disable=SC2034
#
# Test hooks (inert unless set; only installer/test/ sets them):
#   BATHYS_INSTALLER_TEST_KILL_AT=<n>    the script kills itself with SIGKILL at its n-th step
#   BATHYS_INSTALLER_TEST_SYSROOT=<dir>  read /proc/sys, /sys and /etc below <dir>; the root
#                                        helper's scripts read and write /etc, /var/lib and /run
#                                        below it

BS_UNIT_NAME=bathysphere-hostd.service
BS_FLAG_NAME=.cef-enable-remote-debugging
BS_STAGE_NAME=.bathysphere-install.tmp
BS_TMP_SUFFIX=.bathys-new
BS_HOME_TOKEN=--bathys-shortcut=home
BS_OWNER_TOKEN=--bathys-shortcut=
BS_FLATPAK=.var/app/com.valvesoftware.Steam
BS_BACKUP_SUFFIX=.bathysphere-backup
# Earlier versions moved a shortcuts.vdf.bathysphere-backup that was there before (the user's)
# to this name while `bathys home add|remove` ran; every script still puts such a leftover back.
# bathys-steam now never writes over anything at the backup path, so nothing is moved aside.
BS_SAVED_SUFFIX=.bathys-saved
# The manifest marker of a shortcuts.vdf that `bathys home add` created (see bs_vdf_empty).
BS_VDF_MARK=empty-steam-shortcuts
# The manifest marker of a file whose content Bathysphere wrote: it goes only while its SHA-256
# is still the entry's "sha256" (the shortcuts backup `bathys home` records; see bs_unchanged).
BS_UNCHANGED_MARK=unchanged
NL='
'
BS_TILDE='~'
BS_OIFS=$IFS
BS_STEP=0
# The exit code when the user or the environment cannot be used (bathys-verify-clean sets 3).
BS_ENV_FAIL=1
BS_DIE_HOOK=

bs_say() { printf '%s\n' "$*"; }
bs_err() { printf '%s\n' "$*" >&2; }
bs_die() {
	bs_dc=$1
	shift
	printf 'Error: %s\n' "$*" >&2
	if [ -n "$BS_DIE_HOOK" ]; then
		"$BS_DIE_HOOK" "$*"
	fi
	exit "$bs_dc"
}

# One step of work that changes something. The tests kill the script at each step in turn.
bs_step() {
	BS_STEP=$((BS_STEP + 1))
	if [ -n "${BATHYS_INSTALLER_TEST_KILL_AT:-}" ] && [ "$BS_STEP" = "$BATHYS_INSTALLER_TEST_KILL_AT" ]; then
		kill -KILL $$
	fi
}

bs_init() {
	# Shell options from the environment must not change how names and paths are matched: bash
	# turns on what SHELLOPTS and BASHOPTS list (noglob, failglob, nocasematch, pipefail...).
	set +a +e +f +u +C
	if [ -n "${BASH_VERSION:-}" ]; then
		# shellcheck disable=SC3040
		set +o pipefail
		# shellcheck disable=SC3044
		shopt -u failglob nullglob nocaseglob nocasematch dotglob extglob globstar 2>/dev/null
		unset GLOBIGNORE
	fi
	LC_ALL=C
	export LC_ALL
	unset CDPATH
	SYSTEMD_PAGER='cat'
	SYSTEMD_COLORS=0
	PAGER='cat'
	export SYSTEMD_PAGER SYSTEMD_COLORS PAGER
	BS_SYSROOT=${BATHYS_INSTALLER_TEST_SYSROOT:-}
	BS_AWK_PROG=$(cat "$BS_SELF_DIR/lib/manifest.awk") || bs_die "$BS_ENV_FAIL" "cannot read $BS_SELF_DIR/lib/manifest.awk"
	BS_VERSION=unknown
	if [ -f "$BS_SELF_DIR/VERSION" ]; then
		IFS= read -r BS_VERSION <"$BS_SELF_DIR/VERSION" || :
	fi
	BS_TIMEOUT=
	if command -v timeout >/dev/null 2>&1; then
		BS_TIMEOUT=timeout
	fi
}

bs_awk() {
	bs_am=$1
	shift
	awk -v mode="$bs_am" "$BS_AWK_PROG" "$@"
}

# A plain absolute path: no empty, "." or ".." parts, no trailing slash, no control characters.
bs_plain() {
	case $1 in /*) ;; *) return 1 ;; esac
	case $1 in */ | *//* | */./* | */../* | */. | */..) return 1 ;; esac
	case $1 in *[[:cntrl:]]*) return 1 ;; esac
	return 0
}

bs_strip_slashes() {
	BS_S=$1
	while :; do
		case $BS_S in
		/) break ;;
		*/) BS_S=${BS_S%/} ;;
		*) break ;;
		esac
	done
}

# The physical path of a folder in BS_RD (empty if it cannot be entered). Safe for any name.
bs_realdir() {
	BS_RD=$(cd -P -- "$1" 2>/dev/null && pwd -P && echo .) || {
		BS_RD=
		return 1
	}
	BS_RD=${BS_RD%"$NL".}
}

# A trusted path for messages, with ~ for the home folder (in BS_T).
bs_tilde() {
	case $1 in
	"$BS_HOME") BS_T=$BS_TILDE ;;
	"$BS_HOME"/*) BS_T="$BS_TILDE/${1#"$BS_HOME"/}" ;;
	*) BS_T=$1 ;;
	esac
	case $BS_T in *[[:cntrl:]]*) BS_T=$(printf '%s' "$BS_T" | tr '\001-\037\177' '?') ;; esac
}

# Is $1 inside (or equal to) the home folder or the runtime folder? Lexically, either as
# written or as resolved.
bs_inside() {
	case $1 in "$BS_HOME" | "$BS_HOME"/* | "$BS_HOME_REAL" | "$BS_HOME_REAL"/*) return 0 ;; esac
	if [ -n "$BS_RUNBASE" ]; then
		case $1 in "$BS_RUNBASE" | "$BS_RUNBASE"/*) return 0 ;; esac
		if [ -n "$BS_RUN_REAL" ]; then
			case $1 in "$BS_RUN_REAL" | "$BS_RUN_REAL"/*) return 0 ;; esac
		fi
	fi
	return 1
}

# The physical form of a path whose end may not exist yet: its nearest existing folder resolved,
# the rest appended (in BS_RP).
bs_resolve() {
	bs_rp_d=$1
	bs_rp_rest=
	while [ -n "$bs_rp_d" ] && ! bs_there "$bs_rp_d"; do
		bs_rp_rest="/${bs_rp_d##*/}$bs_rp_rest"
		bs_rp_d=${bs_rp_d%/*}
	done
	BS_RP=$1
	if [ -n "$bs_rp_d" ] && bs_realdir "$bs_rp_d"; then
		BS_RP="$BS_RD$bs_rp_rest"
	fi
}

# An XDG base folder: the variable when it is set to an absolute path (it must then be a plain
# path inside the home folder, but not the home folder itself), else the default under the home
# folder. Result in BS_X.
bs_xdg() {
	eval "bs_xv=\${$1-}"
	case $bs_xv in
	/*)
		bs_strip_slashes "$bs_xv"
		bs_xv=$BS_S
		bs_plain "$bs_xv" || bs_die "$BS_ENV_FAIL" "$1 ($bs_xv) is not a plain folder path. Fix or unset it and try again."
		case $bs_xv in
		"$BS_HOME" | "$BS_HOME_REAL") bs_xdg_home "$1" ;;
		"$BS_HOME"/* | "$BS_HOME_REAL"/*) ;;
		*) bs_die "$BS_ENV_FAIL" "$1 points outside your home folder ($bs_xv). Bathysphere keeps everything in your home folder. Unset $1 and try again." ;;
		esac
		bs_resolve "$bs_xv"
		[ "$BS_RP" != "$BS_HOME_REAL" ] || bs_xdg_home "$1"
		BS_X=$bs_xv
		;;
	*) BS_X="$BS_HOME/$2" ;;
	esac
}

bs_xdg_home() {
	bs_die "$BS_ENV_FAIL" "$1 is your home folder itself, so Bathysphere's folder would be ~/bathysphere, next to your own files. Unset $1 and try again."
}

# A folder Bathysphere keeps files in ($2, set through $1) must not be in or around the program
# folder, nor in ~/bathysphere-reports (uninstall.sh removes the data, state and cache folders
# as a whole). Checked as written and as resolved.
bs_place() {
	bs_resolve "$2"
	for bs_pp in "$2" "$BS_RP"; do
		case $bs_pp in "$BS_PREFIX" | "$BS_PREFIX"/* | "$BS_HOME_REAL/.local/lib/bathysphere" | "$BS_HOME_REAL/.local/lib/bathysphere"/*)
			bs_die "$BS_ENV_FAIL" "$1 puts Bathysphere's files inside its program folder (~/.local/lib/bathysphere). Unset $1 and try again."
			;;
		esac
		case $BS_PREFIX/ in "$bs_pp"/*)
			bs_die "$BS_ENV_FAIL" "$1 puts Bathysphere's files around its program folder (~/.local/lib/bathysphere). Unset $1 and try again."
			;;
		esac
		case $bs_pp in "$BS_REPORTS" | "$BS_REPORTS"/* | "$BS_REPORTS_REAL" | "$BS_REPORTS_REAL"/*)
			bs_die "$BS_ENV_FAIL" "$1 puts Bathysphere's files in ~/bathysphere-reports, which is only for your reports. Unset $1 and try again."
			;;
		esac
	done
}

# A runtime folder is used only when it is this user's private folder outside the home folder
# (the XDG rules: owned by the user, mode 0700; an ACL mask may add search rights). Anything else
# could be a folder with the user's own files in it, and uninstall.sh removes what it lists there.
bs_runtime_ok() {
	[ -d "$1" ] || return 1
	bs_realdir "$1" || return 1
	for bs_ro in "$1" "$BS_RD"; do
		case $bs_ro in "$BS_HOME" | "$BS_HOME"/* | "$BS_HOME_REAL" | "$BS_HOME_REAL"/*) return 1 ;; esac
		case $BS_HOME/ in "$bs_ro"/*) return 1 ;; esac
		case $BS_HOME_REAL/ in "$bs_ro"/*) return 1 ;; esac
	done
	[ -n "$(find -H "$1" -prune -type d -user "$BS_UID" ! -perm -040 ! -perm -020 ! -perm -004 ! -perm -002 -print 2>/dev/null)" ]
}

# Check the user and the environment; set every BS_* path (SPEC §2, the same rules as
# bathys_proto::paths).
bs_env() {
	BS_UID=$(id -u 2>/dev/null) || bs_die "$BS_ENV_FAIL" "cannot find out your user id"
	if [ "$BS_UID" = 0 ]; then
		bs_die "$BS_ENV_FAIL" "Do not run this as root or with sudo. Run it as your normal user."
	fi
	bs_eh=${HOME-}
	[ -n "$bs_eh" ] || bs_die "$BS_ENV_FAIL" "HOME is not set. Log in as your normal user and try again."
	case $bs_eh in /*) ;; *) bs_die "$BS_ENV_FAIL" "HOME is not an absolute path ($bs_eh)." ;; esac
	bs_strip_slashes "$bs_eh"
	bs_eh=$BS_S
	[ "$bs_eh" != / ] || bs_die "$BS_ENV_FAIL" "HOME is / . Log in as your normal user and try again."
	bs_plain "$bs_eh" || bs_die "$BS_ENV_FAIL" "HOME is not a plain folder path ($bs_eh)."
	[ -d "$bs_eh" ] || bs_die "$BS_ENV_FAIL" "HOME ($bs_eh) is not a folder."
	if [ -z "$(find -H "$bs_eh" -prune -user "$BS_UID" -print 2>/dev/null)" ]; then
		bs_die "$BS_ENV_FAIL" "HOME ($bs_eh) does not belong to you (user id $BS_UID)."
	fi
	BS_HOME=$bs_eh
	bs_realdir "$BS_HOME" || bs_die "$BS_ENV_FAIL" "cannot enter your home folder ($BS_HOME)."
	BS_HOME_REAL=$BS_RD

	if [ -n "${BATHYS_HOME:-}" ]; then
		bs_die "$BS_ENV_FAIL" "BATHYS_HOME is set. It is only for Bathysphere's own tests. Unset it and try again."
	fi
	BS_PREFIX="$BS_HOME/.local/lib/bathysphere"
	if [ -n "${BATHYS_PREFIX:-}" ] && [ "$BATHYS_PREFIX" != "$BS_PREFIX" ] && [ "$BATHYS_PREFIX" != "$BS_PREFIX/" ]; then
		bs_die "$BS_ENV_FAIL" "BATHYS_PREFIX is set. Bathysphere installs only to ~/.local/lib/bathysphere, because its service starts from there. Unset BATHYS_PREFIX and try again."
	fi
	# ~/bathysphere-reports may be a link to another folder: both names are protected.
	BS_REPORTS="$BS_HOME/bathysphere-reports"
	BS_REPORTS_REAL="$BS_HOME_REAL/bathysphere-reports"
	if [ -d "$BS_REPORTS" ] && bs_realdir "$BS_REPORTS"; then
		BS_REPORTS_REAL=$BS_RD
	fi

	bs_xdg XDG_CONFIG_HOME .config
	BS_CONFIG=$BS_X
	bs_xdg XDG_DATA_HOME .local/share
	BS_DATA_BASE=$BS_X
	bs_xdg XDG_STATE_HOME .local/state
	BS_STATE_BASE=$BS_X
	bs_xdg XDG_CACHE_HOME .cache
	BS_CACHE_BASE=$BS_X
	BS_DATA="$BS_DATA_BASE/bathysphere"
	BS_STATE="$BS_STATE_BASE/bathysphere"
	BS_CACHE="$BS_CACHE_BASE/bathysphere"
	BS_MANIFEST="$BS_STATE/install-manifest.json"
	BS_UNIT_DIR="$BS_CONFIG/systemd/user"
	BS_UNIT="$BS_UNIT_DIR/$BS_UNIT_NAME"
	BS_WANTS_DIR="$BS_UNIT_DIR/graphical-session.target.wants"
	BS_WANTS_LINK="$BS_WANTS_DIR/$BS_UNIT_NAME"
	BS_INST_DIR="$BS_PREFIX/share/bathysphere/installer"
	bs_place XDG_CONFIG_HOME "$BS_UNIT_DIR"
	bs_place XDG_DATA_HOME "$BS_DATA"
	bs_place XDG_STATE_HOME "$BS_STATE"
	bs_place XDG_CACHE_HOME "$BS_CACHE"

	BS_RUNBASE=
	BS_RUN_REAL=
	case ${XDG_RUNTIME_DIR:-} in
	/*)
		bs_strip_slashes "$XDG_RUNTIME_DIR"
		bs_plain "$BS_S" || bs_die "$BS_ENV_FAIL" "XDG_RUNTIME_DIR ($XDG_RUNTIME_DIR) is not a plain folder path."
		if ! bs_runtime_ok "$BS_S"; then
			bs_tilde "$BS_S"
			bs_die "$BS_ENV_FAIL" "XDG_RUNTIME_DIR ($BS_T) is not your private runtime folder. It must be a folder outside your home folder that belongs to you and that only you can open (normally /run/user/$BS_UID). Log in normally, or unset XDG_RUNTIME_DIR, and try again."
		fi
		BS_RUNBASE=$BS_S
		;;
	*)
		if bs_runtime_ok "/run/user/$BS_UID"; then
			BS_RUNBASE="/run/user/$BS_UID"
		fi
		;;
	esac
	BS_RUNTIME=
	if [ -n "$BS_RUNBASE" ]; then
		BS_RUNTIME="$BS_RUNBASE/bathysphere"
		if bs_realdir "$BS_RUNBASE"; then
			BS_RUN_REAL=$BS_RD
		fi
	fi
	BS_STEAM_REALS=
	bs_each_steam_root bs_steam_list_root
}

# ---------------------------------------------------------------------------------------------
# systemd --user
# ---------------------------------------------------------------------------------------------

bs_sysd() {
	bs_systemctl --user "$@"
}

bs_systemctl() {
	if [ -n "$BS_TIMEOUT" ]; then
		timeout 60 systemctl "$@"
	else
		systemctl "$@"
	fi
}

# BS_SD=1 when the user's systemd manager answers. The variables of its environment that matter
# here are decoded into BS_SDE_<name> (systemctl writes a value with a space or a special
# character as $'...').
bs_systemd_probe() {
	BS_SD=0
	unset BS_SDE_HOME BS_SDE_BATHYS_PREFIX BS_SDE_BATHYS_HOME BS_SDE_XDG_CONFIG_HOME BS_SDE_XDG_DATA_HOME \
		BS_SDE_XDG_STATE_HOME BS_SDE_XDG_CACHE_HOME BS_SDE_XDG_RUNTIME_DIR
	command -v systemctl >/dev/null 2>&1 || return 0
	if bs_sd_env=$(bs_sysd show-environment 2>/dev/null); then
		BS_SD=1
		if bs_sd_out=$(printf '%s\n' "$bs_sd_env" | bs_awk sdenv); then
			eval "$bs_sd_out"
		fi
	fi
}

# The manager's value of variable $1 (in BS_V; empty when it is not set).
bs_env_get() {
	eval "BS_V=\${BS_SDE_$1-}"
}

# Resolve a folder the way hostd does when systemd starts it (BS_X), given the manager's HOME.
bs_mgr_dir() {
	bs_env_get "$1"
	case $BS_V in
	/*)
		bs_strip_slashes "$BS_V"
		BS_X=$BS_S
		;;
	*) BS_X="$bs_mh/$2" ;;
	esac
	case $BS_X in "$BS_HOME_REAL" | "$BS_HOME_REAL"/*)
		if [ "$BS_HOME_REAL" != "$BS_HOME" ]; then
			BS_X="$BS_HOME${BS_X#"$BS_HOME_REAL"}"
		fi
		;;
	esac
}

bs_mgr_differs() {
	bs_tilde "$2"
	bs_md_ours=$BS_T
	bs_tilde "$3"
	bs_say "Your shell and systemd do not agree on $1."
	bs_say "  This shell: $bs_md_ours"
	bs_say "  systemd:    $BS_T"
	bs_die 1 "Bathysphere's service would keep its files in another place than this script expects. Make $1 the same in both (or unset it in this shell) and try again."
}

# hostd runs with the manager's environment, not this shell's: refuse when they would put
# Bathysphere's files in different places.
bs_check_manager_env() {
	[ "$BS_SD" = 1 ] || return 0
	bs_env_get HOME
	bs_mh=$BS_V
	[ -n "$bs_mh" ] || return 0
	bs_strip_slashes "$bs_mh"
	bs_mh=$BS_S
	if [ "$bs_mh" != "$BS_HOME" ] && [ "$bs_mh" != "$BS_HOME_REAL" ]; then
		bs_say "Your shell has HOME=$BS_HOME, but systemd runs your services with HOME=$bs_mh."
		bs_die 1 "Run this script as the user who logs in on this device, without changing HOME."
	fi
	bs_env_get BATHYS_PREFIX
	if [ -n "$BS_V" ] && [ "$BS_V" != "$BS_PREFIX" ]; then
		bs_die 1 "systemd sets BATHYS_PREFIX for your services. Bathysphere needs the default (~/.local/lib/bathysphere). Remove BATHYS_PREFIX from your systemd environment and try again."
	fi
	bs_env_get BATHYS_HOME
	if [ -n "$BS_V" ]; then
		bs_die 1 "systemd sets BATHYS_HOME for your services. It is only for Bathysphere's own tests. Remove it from your systemd environment and try again."
	fi
	bs_mgr_dir XDG_CONFIG_HOME .config
	[ "$BS_X" = "$BS_CONFIG" ] || bs_mgr_differs XDG_CONFIG_HOME "$BS_CONFIG" "$BS_X"
	bs_mgr_dir XDG_DATA_HOME .local/share
	[ "$BS_X" = "$BS_DATA_BASE" ] || bs_mgr_differs XDG_DATA_HOME "$BS_DATA_BASE" "$BS_X"
	bs_mgr_dir XDG_STATE_HOME .local/state
	[ "$BS_X" = "$BS_STATE_BASE" ] || bs_mgr_differs XDG_STATE_HOME "$BS_STATE_BASE" "$BS_X"
	bs_mgr_dir XDG_CACHE_HOME .cache
	[ "$BS_X" = "$BS_CACHE_BASE" ] || bs_mgr_differs XDG_CACHE_HOME "$BS_CACHE_BASE" "$BS_X"
	bs_env_get XDG_RUNTIME_DIR
	if [ -n "$BS_V" ] && [ -n "$BS_RUNBASE" ]; then
		bs_strip_slashes "$BS_V"
		if [ "$BS_S" != "$BS_RUNBASE" ] && [ "$BS_S" != "$BS_RUN_REAL" ]; then
			bs_die 1 "Your shell has XDG_RUNTIME_DIR=$BS_RUNBASE, but systemd uses $BS_S. Run this script in your own login session and try again."
		fi
	fi
}

# The unit, with exactly the properties SPEC §2 lists.
bs_unit_text() {
	printf '%s\n' \
		'[Unit]' \
		'Description=Bathysphere host' \
		'After=graphical-session.target' \
		'PartOf=graphical-session.target' \
		'StartLimitIntervalSec=300' \
		'StartLimitBurst=6' \
		'' \
		'[Service]' \
		'Type=notify' \
		'ExecStart=%h/.local/lib/bathysphere/bin/bathys-hostd' \
		'Restart=on-failure' \
		'RestartSec=2' \
		'' \
		'[Install]' \
		'WantedBy=graphical-session.target'
}

# ---------------------------------------------------------------------------------------------
# Processes
# ---------------------------------------------------------------------------------------------

# Pids (in BS_PIDS) of this user's processes whose name is one of the words in $1.
bs_procs() {
	BS_PIDS=
	for bs_pd in /proc/[0-9]*; do
		bs_pc=
		{ IFS= read -r bs_pc <"$bs_pd/comm"; } 2>/dev/null || continue
		bs_pm=0
		for bs_pn in $1; do
			if [ "$bs_pc" = "$bs_pn" ]; then
				bs_pm=1
			fi
		done
		[ "$bs_pm" = 1 ] || continue
		bs_pu=
		bs_ps=
		{
			while IFS= read -r bs_pl; do
				case $bs_pl in
				State:*) bs_ps=${bs_pl#State:} ;;
				Uid:*)
					bs_pu=${bs_pl#Uid:}
					break
					;;
				esac
			done <"$bs_pd/status"
		} 2>/dev/null
		# A process that has exited but was not reaped yet (a zombie) is not running.
		case $bs_ps in *Z* | *X*) continue ;; esac
		bs_pu=${bs_pu#"${bs_pu%%[!	 ]*}"}
		bs_pu=${bs_pu%%[	 ]*}
		[ "$bs_pu" = "$BS_UID" ] || continue
		BS_PIDS="$BS_PIDS ${bs_pd#/proc/}"
	done
	BS_PIDS=${BS_PIDS# }
}

bs_nap() {
	sleep 0.2 2>/dev/null || sleep 1
}

# Wait up to $2 tenths of seconds (roughly) until no process named in $1 is left.
bs_wait_gone() {
	bs_wn=0
	while :; do
		bs_procs "$1"
		[ -n "$BS_PIDS" ] || return 0
		[ "$bs_wn" -lt "$2" ] || return 1
		bs_nap
		bs_wn=$((bs_wn + 2))
	done
}

# ---------------------------------------------------------------------------------------------
# Steam
# ---------------------------------------------------------------------------------------------

# Call "$1" with each Steam root (resolved, each once): the places bathys-steam looks. BS_SR_BASE
# is the root as install.sh records paths in it: resolved, written with HOME as given; or, for
# a root outside the home folder (Steam moved to another drive and linked back), the path in the
# home folder that leads there.
bs_each_steam_root() {
	bs_sr_seen=
	for bs_sr in "$BS_HOME/.steam/steam" "$BS_HOME/.steam/root" "$BS_HOME/.local/share/Steam" \
		"$BS_HOME/$BS_FLATPAK/data/Steam" "$BS_HOME/$BS_FLATPAK/.steam/steam"; do
		[ -d "$bs_sr" ] || continue
		bs_realdir "$bs_sr" || continue
		case "$NL$bs_sr_seen$NL" in *"$NL$BS_RD$NL"*) continue ;; esac
		bs_sr_seen="$bs_sr_seen$NL$BS_RD"
		bs_sr_real=$BS_RD
		bs_plain "$bs_sr_real" || continue
		case $bs_sr_real in
		"$BS_HOME_REAL" | "$BS_HOME_REAL"/*) BS_SR_BASE="$BS_HOME${bs_sr_real#"$BS_HOME_REAL"}" ;;
		*) BS_SR_BASE=$bs_sr ;;
		esac
		"$1" "$bs_sr_real"
	done
}

# Called through bs_each_steam_root.
# shellcheck disable=SC2317
bs_steam_list_root() {
	BS_STEAM_REALS="$BS_STEAM_REALS$1$NL"
}

# Is name $2 in the resolved folder $1 one of the files Bathysphere makes in a Steam root: the
# debug flag or userdata/ in the root, an account folder in userdata/, or config/,
# config/shortcuts.vdf and its backup in userdata/<account>/? $3 = 1: only the debug flag
# counts. (A Steam root may be outside the home folder; these few names are then the only paths
# there that uninstall.sh touches. The folders are only ever removed with rmdir.)
bs_steam_file() {
	bs_sfok=1
	IFS=$NL
	set -f
	for bs_sf in $BS_STEAM_REALS; do
		case $1 in
		"$bs_sf")
			[ "$2" = "$BS_FLAG_NAME" ] && bs_sfok=0
			[ "$2" = userdata ] && [ "$3" != 1 ] && bs_sfok=0
			;;
		"$bs_sf"/userdata)
			[ "$3" = 1 ] && continue
			case $2 in '' | *[!0-9]*) ;; *) bs_sfok=0 ;; esac
			;;
		"$bs_sf"/userdata/*)
			[ "$3" = 1 ] && continue
			bs_sfr=${1#"$bs_sf"/userdata/}
			case $bs_sfr in
			*/config)
				bs_sfa=${bs_sfr%/config}
				case $2 in shortcuts.vdf | "shortcuts.vdf$BS_BACKUP_SUFFIX") ;; *) continue ;; esac
				;;
			*)
				bs_sfa=$bs_sfr
				[ "$2" = config ] || continue
				;;
			esac
			case $bs_sfa in '' | *[!0-9]*) ;; *) bs_sfok=0 ;; esac
			;;
		esac
		[ "$bs_sfok" = 1 ] || break
	done
	set +f
	IFS=$BS_OIFS
	return "$bs_sfok"
}

# Does the shortcuts.vdf at $1 hold no shortcuts? It is then exactly what bathys-steam writes for
# an empty list: the binary VDF map "shortcuts" with nothing in it (13 bytes).
bs_vdf_empty() {
	if [ ! -f "$1" ] || [ -L "$1" ]; then
		return 1
	fi
	bs_ve=$(od -An -tx1 -v -- "$1" 2>/dev/null | tr -d ' \n') || return 1
	[ "$bs_ve" = 0073686f727463757473000808 ]
}

# Is the file at $1 a regular file whose SHA-256 is $2 (the "unchanged" rule)? An empty or
# malformed $2 never matches.
bs_unchanged() {
	if [ ! -f "$1" ] || [ -L "$1" ]; then
		return 1
	fi
	case $2 in '' | *[!0-9a-fA-F]*) return 1 ;; esac
	[ "${#2}" = 64 ] || return 1
	bs_uh=$(sha256sum <"$1" 2>/dev/null) || return 1
	bs_uh=${bs_uh%% *}
	[ "$bs_uh" = "$(printf '%s' "$2" | tr 'A-F' 'a-f')" ]
}

# Temporary files an interrupted `bathys home add|remove` leaves next to a shortcuts file
# (bathys-steam writes .<name>.bathys-tmp-<unique> and renames it). Calls "$1" with each one in
# the config folders of Steam root $2.
bs_steam_tmps() {
	for bs_st in "$2"/userdata/*/config/.shortcuts.vdf.bathys-tmp-* \
		"$2"/userdata/*/config/".shortcuts.vdf$BS_BACKUP_SUFFIX".bathys-tmp-*; do
		if [ -f "$bs_st" ] || [ -L "$bs_st" ]; then
			"$1" "$bs_st"
		fi
	done
}

# Is the shortcuts backup $1 (in Steam root $2, a bs_each_steam_root callback's argument)
# recorded in the loaded manifest, in any of the ways it may be written?
bs_backup_recorded() {
	bs_recorded "$1" && return 0
	bs_recorded "$BS_SR_BASE${1#"$2"}" && return 0
	case $1 in "$BS_HOME_REAL"/*)
		bs_recorded "$BS_HOME${1#"$BS_HOME_REAL"}" && return 0
		;;
	esac
	return 1
}

# Put back the shortcuts backups that were moved aside (BS_SAVED_SUFFIX) by a run that did not
# finish. Called through bs_each_steam_root.
# shellcheck disable=SC2317
bs_saved_restore_root() {
	for bs_k in "$1"/userdata/*/config/"shortcuts.vdf$BS_BACKUP_SUFFIX$BS_SAVED_SUFFIX"; do
		bs_there "$bs_k" || continue
		bs_b=${bs_k%"$BS_SAVED_SUFFIX"}
		if [ -d "$bs_b" ] && [ ! -L "$bs_b" ]; then
			bs_tilde "$bs_k"
			bs_err "Warning: $BS_T could not be put back: a folder is in its place."
			continue
		fi
		bs_step
		mv -f -- "$bs_k" "$bs_b" || bs_err "Warning: could not put back $bs_k"
	done
}

# Does the shortcuts file $1 hold the Home shortcut ($2 = 1) or any Bathysphere shortcut
# ($2 = 0)? Searches the bytes: binary VDF strings end in NUL.
bs_vdf_has() {
	if [ "$2" = 1 ]; then
		tr '\000' '\n' <"$1" 2>/dev/null | grep -q -E -e "(^|[[:space:]])$BS_HOME_TOKEN([[:space:]]|\$)" && return 0
		tr '\000' '\n' <"$1" 2>/dev/null | grep -q -F -e "$BS_PREFIX/bin/bathys-overlay" -e "$BS_PREFIX/bin/bathys-home" && return 0
		return 1
	fi
	tr '\000' '\n' <"$1" 2>/dev/null | grep -q -E -e "(^|[[:space:]])${BS_OWNER_TOKEN}[a-z0-9-]" && return 0
	bs_vdf_has "$1" 1
}

# Decky Loader is installed (the same test as bathys-steam's decky_installed).
bs_decky() {
	[ -e "$BS_HOME/homebrew/services/PluginLoader" ] ||
		[ -e "$BS_SYSROOT/etc/systemd/system/plugin_loader.service" ] ||
		[ -e "$BS_HOME/.config/systemd/user/plugin_loader.service" ]
}

# ---------------------------------------------------------------------------------------------
# The install manifest
# ---------------------------------------------------------------------------------------------

# Load a manifest into M_* (see lib/manifest.awk). Returns 0 (loaded, or no file: BS_M_EXISTS=0)
# or 2 with BS_M_ERR set. Never changes anything.
bs_manifest_load() {
	BS_M_EXISTS=0
	BS_M_ERR=
	M_N=0
	M_FORM=array
	if [ -L "$1" ]; then
		BS_M_ERR="it is a symbolic link"
		return 2
	fi
	[ -e "$1" ] || return 0
	if [ ! -f "$1" ] || [ ! -r "$1" ]; then
		BS_M_ERR="it is not a readable file"
		return 2
	fi
	BS_M_EXISTS=1
	bs_ml_sz=$(wc -c <"$1" 2>/dev/null) || bs_ml_sz=-1
	bs_ml_sz=$((bs_ml_sz + 0))
	if [ "$bs_ml_sz" -lt 0 ] || [ "$bs_ml_sz" -gt 16777216 ]; then
		BS_M_ERR="it is larger than 16 MiB or cannot be read"
		return 2
	fi
	bs_ml_nz=$(tr -d '\000' <"$1" | wc -c)
	if [ "$((bs_ml_nz + 0))" -ne "$bs_ml_sz" ]; then
		BS_M_ERR="it contains NUL bytes"
		return 2
	fi
	if ! bs_ml_out=$(bs_awk manifest <"$1" 2>/dev/null); then
		BS_M_ERR=$(bs_awk manifest <"$1" 2>&1 >/dev/null)
		BS_M_ERR=$(printf '%s' "${BS_M_ERR:-unknown error}" | tr '\001-\037\177' '?')
		return 2
	fi
	eval "$bs_ml_out"
	return 0
}

# Write a manifest atomically: $1 the file, $2 entries to add ("file|dir<TAB><path>" lines),
# $3 paths whose entries are removed. The temporary file sits next to the manifest, in the
# state folder that uninstall.sh removes as a whole.
bs_manifest_write() {
	bs_mw_tmp="${1%/*}/.install-manifest.json$BS_TMP_SUFFIX"
	if [ -L "$1" ]; then
		bs_err "Error: the install manifest is a symbolic link; it was not changed."
		return 1
	fi
	bs_mw_in=/dev/null
	if [ -e "$1" ]; then
		bs_mw_in=$1
	fi
	rm -f -- "$bs_mw_tmp"
	if ! (umask 077 && BATHYS_M_ADD=$2 BATHYS_M_DEL=$3 bs_awk write <"$bs_mw_in" >"$bs_mw_tmp"); then
		rm -f -- "$bs_mw_tmp"
		bs_err "Error: could not update the install manifest ($1)."
		return 1
	fi
	chmod 600 -- "$bs_mw_tmp" && mv -f -- "$bs_mw_tmp" "$1"
}

# Is path $1 recorded (as a path, file or dir entry) in the loaded manifest? BS_RK is the kind
# of the first entry that records it.
bs_recorded() {
	bs_ri=1
	BS_RK=
	bs_rp=
	while [ "$bs_ri" -le "$M_N" ]; do
		eval "BS_RK=\$M_K$bs_ri"
		case $BS_RK in path | file | dir)
			eval "bs_rp=\$M_P$bs_ri"
			if [ "$bs_rp" = "$1" ]; then
				return 0
			fi
			;;
		esac
		bs_ri=$((bs_ri + 1))
	done
	BS_RK=
	return 1
}

# Indices (in BS_LINKDIRS) of recorded folders that are now symbolic links. Nothing below them
# is touched.
bs_find_linkdirs() {
	BS_LINKDIRS=
	bs_li=1
	bs_lk=
	bs_lp=
	while [ "$bs_li" -le "$M_N" ]; do
		eval "bs_lk=\$M_K$bs_li"
		if [ "$bs_lk" = dir ]; then
			eval "bs_lp=\$M_P$bs_li"
			if [ -L "$bs_lp" ]; then
				BS_LINKDIRS="$BS_LINKDIRS $bs_li"
			fi
		fi
		bs_li=$((bs_li + 1))
	done
	BS_EC_LASTP=
}

# Check a recorded path before anything acts on it. Returns 0 with BS_EC "ok" (BS_ER is the
# path with its folder resolved) or "gone" (its folder does not exist), or 1 with BS_EC saying
# why the entry is refused: not absolute, not plain, "." or "..", outside the home and runtime
# folders, inside ~/bathysphere-reports, one of gamescope's files, below a recorded folder that
# is now a symbolic link, or in a folder that leads outside through a symbolic link. The one
# exception to "outside": the few files Bathysphere makes in a Steam root (bs_steam_file) when
# Steam's folder is a link to another drive; hostd records the debug flag there as resolved.
bs_entry_check() {
	BS_ER=
	case $1 in /*) ;; *)
		BS_EC="not an absolute path"
		return 1
		;;
	esac
	case $1 in */ | *//*)
		BS_EC="not a plain path"
		return 1
		;;
	esac
	case $1 in */./* | */../* | */. | */..)
		BS_EC="it has . or .. in it"
		return 1
		;;
	esac
	case $1 in
	"$BS_HOME" | "$BS_HOME_REAL" | "$BS_RUNBASE" | "$BS_RUN_REAL")
		BS_EC="it is your home or runtime folder itself"
		return 1
		;;
	esac
	bs_eb=${1##*/}
	bs_eout=0
	if ! bs_inside "$1"; then
		if [ "$bs_eb" != "$BS_FLAG_NAME" ]; then
			BS_EC="it is outside your home folder"
			return 1
		fi
		bs_eout=1
	fi
	case $1 in "$BS_REPORTS" | "$BS_REPORTS"/* | "$BS_REPORTS_REAL" | "$BS_REPORTS_REAL"/*)
		BS_EC="it is in ~/bathysphere-reports, which is never removed"
		return 1
		;;
	esac
	if bs_gamescope "$1"; then
		BS_EC="it is one of gamescope's files"
		return 1
	fi
	bs_ed=
	for bs_ei in $BS_LINKDIRS; do
		eval "bs_ed=\$M_P$bs_ei"
		case $1 in "$bs_ed"/*)
			BS_EC="a folder Bathysphere made on its way was replaced by a symbolic link"
			return 1
			;;
		esac
	done
	bs_ep=${1%/*}
	if [ "$bs_ep" != "$BS_EC_LASTP" ] || [ -z "$BS_EC_LASTP" ]; then
		BS_EC_LASTP=$bs_ep
		if bs_realdir "$bs_ep"; then
			BS_EC_LASTR=$BS_RD
		else
			BS_EC_LASTR=
		fi
	fi
	if [ -z "$BS_EC_LASTR" ]; then
		BS_EC=gone
		return 0
	fi
	bs_ein=0
	if [ "$bs_eout" = 0 ]; then
		case $BS_EC_LASTR in "$BS_HOME_REAL" | "$BS_HOME_REAL"/*) bs_ein=1 ;; esac
		if [ -n "$BS_RUN_REAL" ]; then
			case $BS_EC_LASTR in "$BS_RUN_REAL" | "$BS_RUN_REAL"/*) bs_ein=1 ;; esac
		fi
	fi
	if [ "$bs_ein" = 0 ] && ! bs_steam_file "$BS_EC_LASTR" "$bs_eb" "$bs_eout"; then
		if [ "$bs_eout" = 1 ]; then
			BS_EC="it is outside your home folder"
		else
			BS_EC="its folder leads outside your home folder through a symbolic link"
		fi
		return 1
	fi
	BS_ER="$BS_EC_LASTR/$bs_eb"
	case $BS_ER in "$BS_REPORTS_REAL" | "$BS_REPORTS_REAL"/*)
		BS_EC="it is in ~/bathysphere-reports, which is never removed"
		return 1
		;;
	esac
	if bs_gamescope "$BS_ER"; then
		BS_EC="it is one of gamescope's files"
		return 1
	fi
	BS_EC=ok
	return 0
}

# Is $1 in the runtime folder and named gamescope.* or gamescope-* (SPEC §2: CachyOS deletes
# those, and Bathysphere never touches them), or inside such a folder?
bs_gamescope() {
	[ -n "$BS_RUNBASE" ] || return 1
	case $1 in "$BS_RUNBASE"/gamescope[.-]*) return 0 ;; esac
	if [ -n "$BS_RUN_REAL" ]; then
		case $1 in "$BS_RUN_REAL"/gamescope[.-]*) return 0 ;; esac
	fi
	return 1
}

# Is anything (a dangling symbolic link included) at $1?
bs_there() {
	[ -e "$1" ] || [ -L "$1" ]
}

# Is the folder $1 empty? (It must exist.)
bs_dir_empty() {
	for bs_de in "$1"/* "$1"/.[!.]* "$1"/..?*; do
		if [ -e "$bs_de" ] || [ -L "$bs_de" ]; then
			return 1
		fi
	done
	return 0
}

# The name of the temporary file the installer uses while it replaces $1 (in BS_TN).
bs_tmpname() {
	BS_TN="${1%/*}/.${1##*/}$BS_TMP_SUFFIX"
}

# Remove a folder tree without following symbolic links. Read-only folders inside (installed
# plugin versions) are made writable first, again without following links.
bs_rmtree() {
	if [ -L "$1" ]; then
		rm -f -- "$1"
		return
	fi
	[ -e "$1" ] || return 0
	if [ -d "$1" ]; then
		find "$1" -type d ! -perm -0700 -exec chmod u+rwx {} \; 2>/dev/null
	fi
	rm -rf -- "$1"
	[ ! -e "$1" ] && [ ! -L "$1" ]
}

# A fingerprint of ~/bathysphere-reports (names, types, modes, sizes and times), and of what is
# in it when it is a link to a folder.
bs_reports_fp() {
	if [ -e "$BS_REPORTS" ] || [ -L "$BS_REPORTS" ]; then
		# Only compared with itself, before and after; odd names cannot do harm here.
		# shellcheck disable=SC2012
		{
			ls -lnd -- "$BS_REPORTS"
			if [ -d "$BS_REPORTS" ]; then
				ls -lnRA -- "$BS_REPORTS/"
			fi
		} 2>&1 | cksum
	else
		echo none
	fi
}

# ---------------------------------------------------------------------------------------------
# The root helper (SPEC §2, §12): install-helper.sh and uninstall-helper.sh, which run as root,
# write only these paths; uninstall.sh only looks at them.
# ---------------------------------------------------------------------------------------------

BS_H_SOCKET_NAME=bathysphere-helper.socket
BS_H_SERVICE_NAME=bathysphere-helper.service

bs_h_paths() {
	BS_H_DIR="$BS_SYSROOT/var/lib/bathysphere-helper"
	BS_H_BIN="$BS_H_DIR/bathys-helper"
	BS_H_SOCKET="$BS_SYSROOT/etc/systemd/system/$BS_H_SOCKET_NAME"
	BS_H_SERVICE="$BS_SYSROOT/etc/systemd/system/$BS_H_SERVICE_NAME"
	BS_H_LINK="$BS_SYSROOT/etc/systemd/system/sockets.target.wants/$BS_H_SOCKET_NAME"
	BS_H_PAM="$BS_SYSROOT/etc/pam.d/bathysphere-helper"
	BS_H_SOCK="$BS_SYSROOT/run/bathysphere-helper.sock"
}

# Is anything of the helper's there?
bs_h_installed() {
	bs_h_paths
	for bs_hp in "$BS_H_DIR" "$BS_H_SOCKET" "$BS_H_SERVICE" "$BS_H_PAM"; do
		bs_there "$bs_hp" && return 0
	done
	return 1
}

# Only root runs the helper's scripts ($1 is the script's name).
bs_h_root() {
	[ "$(id -u 2>/dev/null)" = 0 ] || bs_die 1 "Run it as root: sudo bash $1"
}

# What is at $1, never following a symbolic link (in BS_HK): "none"; find's letter for its type
# (f, d, l, s...) when root owns it; "other" when someone else does.
bs_h_kind() {
	BS_HK=none
	bs_there "$1" || return 0
	BS_HK=$(find "$1" -prune -user 0 -printf %y 2>/dev/null)
	[ -n "$BS_HK" ] || BS_HK=other
}

# Is every folder from / down to $1 a real folder (not a symbolic link) that root owns and that
# group and others cannot write to? The scripts write only in such folders.
bs_h_safe() {
	bs_hd=$BS_SYSROOT
	bs_hr=${1#/}
	while :; do
		[ -n "$(find "${bs_hd:-/}" -prune -user 0 -type d ! -perm -020 ! -perm -002 -print 2>/dev/null)" ] || return 1
		[ -n "$bs_hr" ] || return 0
		bs_hd="$bs_hd/${bs_hr%%/*}"
		case $bs_hr in */*) bs_hr=${bs_hr#*/} ;; *) bs_hr= ;; esac
	done
}

# Stop and disable the helper, then remove its socket unit, service unit, PAM file and program
# and their .bathys-new copies: only regular files root owns, and the program only in a real
# folder of root's. Anything else at those paths is left and added to BS_H_LEFT.
bs_h_remove() {
	bs_step
	bs_systemctl disable --now "$BS_H_SOCKET_NAME" >/dev/null 2>&1
	bs_step
	bs_systemctl stop "$BS_H_SERVICE_NAME" >/dev/null 2>&1
	bs_h_kind "$BS_H_DIR"
	bs_hb=
	[ "$BS_HK" != d ] || bs_hb=$BS_H_BIN
	for bs_hp in "$BS_H_SOCKET" "$BS_H_SERVICE" "$BS_H_PAM" "$bs_hb"; do
		[ -n "$bs_hp" ] || continue
		bs_tmpname "$bs_hp"
		for bs_hq in "$bs_hp" "$BS_TN"; do
			bs_h_kind "$bs_hq"
			case $BS_HK in
			none) ;;
			f)
				bs_step
				rm -f -- "$bs_hq" || BS_H_LEFT="$BS_H_LEFT  ${bs_hq#"$BS_SYSROOT"}$NL"
				;;
			*) BS_H_LEFT="$BS_H_LEFT  ${bs_hq#"$BS_SYSROOT"}$NL" ;;
			esac
		done
	done
	bs_step
	bs_systemctl daemon-reload >/dev/null 2>&1
	bs_systemctl reset-failed "$BS_H_SOCKET_NAME" "$BS_H_SERVICE_NAME" >/dev/null 2>&1
	if bs_there "$BS_H_LINK"; then
		BS_H_LEFT="$BS_H_LEFT  ${BS_H_LINK#"$BS_SYSROOT"}$NL"
	fi
}
