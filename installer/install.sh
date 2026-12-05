#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck source-path=SCRIPTDIR
#
# install.sh: install Bathysphere for the user who runs it (SPEC §2, §9.4).
#
#   bash install.sh [--no-start] [--no-home] [--help]
#
# Run it from the unpacked release folder (bathysphere-<ver>-x86_64/); the working folder does
# not matter. It never asks for a password and never uses sudo. It writes only inside your home
# folder:
#   ~/.local/lib/bathysphere/                          bin/, share/, and a copy of uninstall.sh
#                                                      in share/bathysphere/installer/
#   ~/.config/systemd/user/bathysphere-hostd.service   the service (enabled for the graphical
#                                                      session; systemd adds the link in
#                                                      graphical-session.target.wants/)
#   ~/.local/state/bathysphere/install-manifest.json   every path it created
# and, while Steam is closed, adds the "Bathysphere" Home shortcut to Steam (`bathys home add`).
# XDG_CONFIG_HOME and XDG_STATE_HOME move the last two when set to absolute paths (inside the
# home folder; not the home folder itself, the program folder or ~/bathysphere-reports).
#
# Every path is recorded in the install manifest before it is created; files are copied to a
# temporary name next to their target (.<name>.bathys-new, covered by the target's record) and
# renamed into place. An interrupted install therefore leaves only recorded paths, and running
# install.sh or uninstall.sh again cleans up. It refuses to overwrite a file or a unit it did not
# create. What `bathys home add` writes is recorded first too: shortcuts.vdf when an account has
# none (marked "removeIf": "empty-steam-shortcuts": uninstall.sh removes it only while it holds no
# shortcuts) and a missing config folder; `bathys home add` itself records, before it writes
# them, the folders and files it creates, among them the backup it makes of an existing
# shortcuts.vdf (marked "removeIf": "unchanged" with its SHA-256: removed only as it was
# written). A backup that was there before is the user's: bathys never writes over it and nothing
# records it. Only the temporary files bathys itself writes (.shortcuts.vdf.bathys-tmp-*) cannot
# be named in advance; uninstall.sh removes them and bathys-verify-clean reports them. When the
# release folder holds SOURCE-NOTE (a test build from a dirty tree), its first line is shown
# before anything is installed.
#
# Exit codes: 0 installed, 1 failed, 2 usage error.

bs_usage() {
	printf '%s\n' \
		"Usage: bash install.sh [--no-start] [--no-home] [--help]" \
		"" \
		"Installs Bathysphere for you, in ~/.local/lib/bathysphere. No password needed." \
		"" \
		"  --no-start   enable the Bathysphere service but do not start it now" \
		"  --no-home    do not add the Bathysphere shortcut to Steam" \
		"  --help       show this help" \
		"" \
		"To remove Bathysphere again: bash uninstall.sh"
}

case $0 in */*) bs_self=$0 ;; *) bs_self=./$0 ;; esac
BS_SELF_DIR=$(CDPATH='' cd -P -- "${bs_self%/*}" 2>/dev/null && pwd -P && echo .) || BS_SELF_DIR=
BS_SELF_DIR=${BS_SELF_DIR%'
.'}
if [ -z "$BS_SELF_DIR" ] || [ ! -f "$BS_SELF_DIR/lib/common.sh" ]; then
	printf '%s\n' "Error: cannot find the files next to install.sh. Unpack the release and run: bash install.sh" >&2
	exit 1
fi
# shellcheck source=lib/common.sh
. "$BS_SELF_DIR/lib/common.sh"

# ---------------------------------------------------------------------------------------------

bs_i_platform() {
	bs_os=$(uname -s 2>/dev/null)
	bs_arch=$(uname -m 2>/dev/null)
	[ "$bs_os" = Linux ] || bs_die 1 "Bathysphere runs on Linux (SteamOS, CachyOS and similar). This system is $bs_os."
	[ "$bs_arch" = x86_64 ] || bs_die 1 "This release is for x86_64 devices. This one is $bs_arch."
}

# Check the download against PAYLOAD.sha256 before anything is copied.
bs_i_payload() {
	cd -P -- "$BS_SELF_DIR" || bs_die 1 "cannot enter $BS_SELF_DIR"
	if [ ! -f PAYLOAD.sha256 ] || [ ! -f VERSION ]; then
		bs_die 1 "This folder has no PAYLOAD.sha256 or VERSION, so it is not an unpacked release. Download bathysphere-<version>-x86_64.tar.gz, unpack it and run install.sh from there."
	fi
	bs_odd=$(find . ! -type f ! -type d -print 2>/dev/null | head -n 5)
	if [ -n "$bs_odd" ]; then
		bs_die 1 "The release folder holds links or special files, which a release never has. Unpack the download again."
	fi
	bs_listed=$(bs_awk payload <PAYLOAD.sha256) || bs_die 1 "PAYLOAD.sha256 is damaged. Download the release again."
	bs_found=$(find . -type f ! -path ./PAYLOAD.sha256 -print | sed 's|^\./||' | sort)
	bs_listed=$(printf '%s\n' "$bs_listed" | sort)
	if [ "$bs_listed" != "$bs_found" ]; then
		bs_die 1 "The files in this folder do not match PAYLOAD.sha256 (files are missing or were added). Download and unpack the release again."
	fi
	if ! sha256sum -c PAYLOAD.sha256 >/dev/null 2>&1; then
		bs_err "These files do not match their checksums:"
		sha256sum -c PAYLOAD.sha256 2>/dev/null | grep -v ': OK$' | head -n 10 >&2
		bs_die 1 "The download is damaged or was changed. Nothing was installed. Download the release again."
	fi
	for bs_f in bin/bathys bin/bathys-hostd bin/bathys-sandbox bin/bathys-overlay share/bathysphere/runtime.wasm \
		uninstall.sh bathys-verify-clean lib/common.sh lib/verify.sh lib/manifest.awk; do
		[ -f "$bs_f" ] || bs_die 1 "The release has no $bs_f. Download the release again."
	done
	bs_odd=$(printf '%s\n' "$bs_found" | grep -v -e '^bin/' -e '^share/' -e '^lib/' -e '^LICENSES/' | grep -v -x -e install.sh \
		-e uninstall.sh -e bathys-verify-clean -e README.txt -e VERSION -e SOURCE-NOTE -e install-helper.sh -e uninstall-helper.sh)
	if [ -n "$bs_odd" ]; then
		bs_say "Note: the release holds files this installer does not use:"
		printf '%s\n' "$bs_odd" | sed 's/^/  /'
	fi
	# The root helper is installed apart, with install-helper.sh.
	BS_I_FILES_REL=$(printf '%s\n' "$bs_found" | grep -e '^bin/' -e '^share/' | grep -v -x bin/bathys-helper)
	BS_I_DIRS_REL=$(find bin share -type d -print | sort)
	BS_I_LIB_REL=$(printf '%s\n' "$bs_found" | grep -e '^lib/')
}

# A test build from a dirty tree carries SOURCE-NOTE (installer/release/build-release.sh): its
# first line ("NOT FOR PUBLICATION: TEST BUILD FROM A DIRTY TREE") is shown before anything is
# installed. Control characters never reach the terminal.
bs_i_source_note() {
	[ -f "$BS_SELF_DIR/SOURCE-NOTE" ] || return 0
	bs_sn=$(head -n 1 -- "$BS_SELF_DIR/SOURCE-NOTE" 2>/dev/null | cut -c1-200 | tr '\000-\011\013-\037\177' '?')
	[ -n "$bs_sn" ] || bs_sn="SOURCE-NOTE: this is a test build"
	bs_say ""
	bs_say "$bs_sn"
	bs_say "(This release has a SOURCE-NOTE file: see it for what this test build is.)"
	bs_say ""
}

# Everything the install will create: BS_I_DIRS (parents first), BS_I_FILES
# ("<source><TAB><target><TAB><mode>" lines), and BS_I_ADD for the manifest.
bs_i_plan() {
	BS_I_DIRS=
	BS_I_FILES=
	BS_I_ADD=
	BS_I_CONFLICTS=
	bs_i_chain "$BS_PREFIX"
	IFS=$NL
	set -f
	for bs_r in $BS_I_DIRS_REL; do
		bs_i_dir "$BS_PREFIX/$bs_r"
	done
	set +f
	IFS=$BS_OIFS
	bs_i_dir "$BS_PREFIX/share"
	bs_i_dir "$BS_PREFIX/share/bathysphere"
	bs_i_dir "$BS_INST_DIR"
	bs_i_dir "$BS_INST_DIR/lib"
	IFS=$NL
	set -f
	for bs_r in $BS_I_FILES_REL; do
		case $bs_r in bin/* | share/bathysphere/python/bin/*) bs_m=755 ;; *) bs_m=644 ;; esac
		bs_i_file "$bs_r" "$BS_PREFIX/$bs_r" "$bs_m"
	done
	for bs_r in $BS_I_LIB_REL; do
		bs_i_file "$bs_r" "$BS_INST_DIR/$bs_r" 644
	done
	set +f
	IFS=$BS_OIFS
	bs_i_file uninstall.sh "$BS_INST_DIR/uninstall.sh" 755
	bs_i_file bathys-verify-clean "$BS_INST_DIR/bathys-verify-clean" 755
	bs_i_file VERSION "$BS_INST_DIR/VERSION" 644
	# The service.
	bs_i_chain "$BS_UNIT_DIR"
	bs_i_target "$BS_UNIT" "the service file"
	BS_I_ADD="${BS_I_ADD}file	$BS_UNIT$NL"
	# What `systemctl --user enable` creates.
	if [ ! -e "$BS_WANTS_DIR" ] && [ ! -L "$BS_WANTS_DIR" ]; then
		BS_I_ADD="${BS_I_ADD}dir	$BS_WANTS_DIR$NL"
	fi
	if bs_there "$BS_WANTS_LINK" && ! bs_recorded "$BS_WANTS_LINK"; then
		bs_tilde "$BS_WANTS_LINK"
		BS_I_CONFLICTS="$BS_I_CONFLICTS  $BS_T$NL"
	fi
	BS_I_ADD="${BS_I_ADD}file	$BS_WANTS_LINK$NL"
	# hostd creates its data and cache folders with all missing parents. Make (and record)
	# missing parents here, so nothing hostd makes is left unrecorded.
	bs_i_chain "$BS_DATA_BASE"
	bs_i_chain "$BS_CACHE_BASE"
	bs_i_physical "$BS_PREFIX"
	bs_i_physical "$BS_UNIT_DIR"
	bs_i_physical "$BS_STATE"
	bs_i_physical "$BS_DATA"
	bs_i_physical "$BS_CACHE"
}

# Every folder from the home folder down to $1 (bs_i_dir each, parents first).
bs_i_chain() {
	case $1 in
	"$BS_HOME"/*) bs_cb=$BS_HOME ;;
	"$BS_HOME_REAL"/*) bs_cb=$BS_HOME_REAL ;;
	*) return 0 ;;
	esac
	bs_cr=${1#"$bs_cb"/}
	bs_cd=$bs_cb
	while [ -n "$bs_cr" ]; do
		bs_cd="$bs_cd/${bs_cr%%/*}"
		case $bs_cr in */*) bs_cr=${bs_cr#*/} ;; *) bs_cr= ;; esac
		bs_i_dir "$bs_cd"
	done
}

# The nearest existing folder on the way to $1 must really be inside the home folder, or
# uninstall.sh could not remove what is written there (it never works through a link that leads
# outside).
bs_i_physical() {
	bs_pd=$1
	while ! bs_there "$bs_pd"; do
		bs_pd=${bs_pd%/*}
		[ -n "$bs_pd" ] || return 0
	done
	bs_realdir "$bs_pd" || return 0
	case $BS_RD in "$BS_HOME_REAL" | "$BS_HOME_REAL"/*) return 0 ;; esac
	bs_tilde "$bs_pd"
	bs_die 1 "$BS_T leads outside your home folder (to $BS_RD) through a symbolic link. Bathysphere keeps everything inside your home folder."
}

# A folder the install needs: recorded and created only if it is missing. Inside the program
# folder, an existing folder must be one this installer made. A file the old install has where
# this one has a folder is no conflict while planning (BS_I_FINAL=0): bs_i_drop_old removes it.
bs_i_dir() {
	case "$NL$BS_I_DIRS$NL" in *"$NL$1$NL"*) return 0 ;; esac
	BS_I_DIRS="$BS_I_DIRS$1$NL"
	if bs_there "$1"; then
		case $1 in
		"$BS_PREFIX" | "$BS_PREFIX"/*)
			if [ -L "$1" ] || ! bs_recorded "$1"; then
				bs_tilde "$1"
				BS_I_CONFLICTS="$BS_I_CONFLICTS  $BS_T$NL"
			elif [ ! -d "$1" ]; then
				if [ "$BS_I_FINAL" = 1 ] || [ ! -f "$1" ] || [ "$BS_RK" = dir ]; then
					bs_tilde "$1"
					BS_I_CONFLICTS="$BS_I_CONFLICTS  $BS_T (should be a folder)$NL"
				fi
			fi
			;;
		*)
			# A parent folder may be a link to a folder (bs_i_physical checks where it leads).
			if [ ! -d "$1" ]; then
				bs_tilde "$1"
				BS_I_CONFLICTS="$BS_I_CONFLICTS  $BS_T (should be a folder)$NL"
			fi
			;;
		esac
		return 0
	fi
	BS_I_ADD="${BS_I_ADD}dir	$1$NL"
}

# A target file: if something is already there, it must be a file this installer made (bs_i_copy
# replaces a symbolic link there, without following it). A folder the old install has where this
# one has a file is no conflict while planning (BS_I_FINAL=0): bs_i_drop_old removes it.
bs_i_target() {
	if bs_there "$1"; then
		if [ -d "$1" ] && [ ! -L "$1" ]; then
			bs_tt_ok=0
			case $1 in "$BS_PREFIX"/*)
				if [ "$BS_I_FINAL" = 0 ] && bs_recorded "$1" && [ "$BS_RK" != file ]; then
					bs_tt_ok=1
				fi
				;;
			esac
			if [ "$bs_tt_ok" = 0 ]; then
				bs_tilde "$1"
				BS_I_CONFLICTS="$BS_I_CONFLICTS  $BS_T (a folder)$NL"
			fi
		elif ! bs_recorded "$1"; then
			bs_tilde "$1"
			BS_I_CONFLICTS="$BS_I_CONFLICTS  $BS_T$NL"
		fi
	fi
}

bs_i_file() {
	bs_i_target "$2"
	BS_I_FILES="$BS_I_FILES$1	$2	$3$NL"
	BS_I_ADD="${BS_I_ADD}file	$2$NL"
}

bs_i_load_manifest() {
	bs_manifest_load "$BS_MANIFEST"
	bs_rc=$?
	if [ "$bs_rc" != 0 ]; then
		bs_tilde "$BS_MANIFEST"
		bs_die 1 "The install record $BS_T cannot be read exactly ($BS_M_ERR). Nothing was changed. Keep that file where it is: uninstall.sh needs it to find what Bathysphere made. Ask for help, and send that file along."
	fi
}

bs_i_conflicts() {
	[ -n "$BS_I_CONFLICTS" ] || return 0
	bs_err "These paths exist, but this installer did not make them:"
	printf '%s' "$BS_I_CONFLICTS" >&2
	if [ "$BS_I_FINAL" = 1 ]; then
		bs_die 1 "Bathysphere does not overwrite files it did not create. Move them away (or remove them) and run install.sh again."
	fi
	bs_die 1 "Bathysphere does not overwrite files it did not create. Move them away (or remove them) and run install.sh again. Nothing was changed."
}

bs_i_space() {
	bs_need=$(du -sk bin share lib 2>/dev/null | awk '{ s += $1 } END { print s + 0 }')
	bs_free=$(df -Pk "$BS_HOME" 2>/dev/null | awk 'NR == 2 { print $4 + 0 }')
	if [ -n "$bs_free" ] && [ "$bs_free" -gt 0 ] && [ "$bs_free" -lt $((bs_need * 2 + 16384)) ]; then
		bs_die 1 "There is not enough free space in your home folder ($bs_free KiB free, about $((bs_need * 2 + 16384)) KiB needed). Nothing was changed."
	fi
}

bs_i_warn() {
	BS_I_WARNINGS="$BS_I_WARNINGS  - $*$NL"
}

# Sandbox prerequisites (SPEC §5.1). Only warnings: `bathys doctor` checks them properly.
bs_i_sandbox_checks() {
	BS_I_WARNINGS=
	command -v bwrap >/dev/null 2>&1 || bs_i_warn "bubblewrap (bwrap) is not installed. Plugins need it for their sandbox."
	bs_v=
	if [ -r "$BS_SYSROOT/proc/sys/kernel/unprivileged_userns_clone" ]; then
		IFS= read -r bs_v <"$BS_SYSROOT/proc/sys/kernel/unprivileged_userns_clone" || :
		[ "$bs_v" != 0 ] || bs_i_warn "Unprivileged user namespaces are turned off (kernel.unprivileged_userns_clone = 0)."
	fi
	bs_v=
	if [ -r "$BS_SYSROOT/proc/sys/user/max_user_namespaces" ]; then
		IFS= read -r bs_v <"$BS_SYSROOT/proc/sys/user/max_user_namespaces" || :
		[ "$bs_v" != 0 ] || bs_i_warn "User namespaces are turned off (user.max_user_namespaces = 0)."
	fi
	bs_v=
	if [ -r "$BS_SYSROOT/proc/sys/kernel/apparmor_restrict_unprivileged_userns" ]; then
		IFS= read -r bs_v <"$BS_SYSROOT/proc/sys/kernel/apparmor_restrict_unprivileged_userns" || :
		[ "$bs_v" != 1 ] || bs_i_warn "AppArmor limits unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns = 1)."
	fi
	bs_v=
	if [ -r "$BS_SYSROOT/sys/kernel/security/lsm" ]; then
		IFS= read -r bs_v <"$BS_SYSROOT/sys/kernel/security/lsm" || :
		case ",$bs_v," in *,landlock,*) ;; *) bs_i_warn "Landlock is not turned on in this kernel (it is not listed in /sys/kernel/security/lsm)." ;; esac
	else
		bs_i_warn "Could not read /sys/kernel/security/lsm to check for Landlock."
	fi
}

# The state folder must exist before the manifest can. When its parents are missing too, they
# are made inside a staging folder (a fixed name that install.sh, uninstall.sh and
# bathys-verify-clean all know), recorded in the manifest written there, and moved into place
# with one rename. So an interrupted install never leaves an unrecorded folder.
bs_i_state_dir() {
	bs_sd=${BS_STATE%/*}
	while :; do
		if [ -d "$bs_sd/$BS_STAGE_NAME" ] && [ ! -L "$bs_sd/$BS_STAGE_NAME" ]; then
			bs_rmtree "$bs_sd/$BS_STAGE_NAME"
		fi
		case $bs_sd in "$BS_HOME" | "$BS_HOME_REAL" | /) break ;; esac
		bs_sd=${bs_sd%/*}
		[ -n "$bs_sd" ] || break
	done
	if [ -L "$BS_STATE" ]; then
		bs_tilde "$BS_STATE"
		bs_die 1 "$BS_T is a symbolic link. Bathysphere keeps its state in a real folder. Move the link away and try again."
	fi
	[ -d "$BS_STATE" ] && return 0
	bs_top=$BS_STATE
	while :; do
		bs_par=${bs_top%/*}
		if bs_there "$bs_par"; then
			break
		fi
		bs_top=$bs_par
	done
	if [ ! -d "$bs_par" ]; then
		bs_tilde "$bs_par"
		bs_die 1 "$BS_T is not a folder."
	fi
	if [ "$bs_top" = "$BS_STATE" ]; then
		bs_step
		mkdir -m 700 -- "$BS_STATE" || bs_die 1 "cannot create $BS_STATE"
		return 0
	fi
	bs_stage="$bs_par/$BS_STAGE_NAME"
	bs_rel=${BS_STATE#"$bs_par"/}
	bs_add=
	bs_d=$bs_top
	while [ "$bs_d" != "$BS_STATE" ]; do
		bs_add="${bs_add}dir	$bs_d$NL"
		bs_rest=${BS_STATE#"$bs_d"/}
		bs_d="$bs_d/${bs_rest%%/*}"
	done
	bs_step
	mkdir -m 700 -- "$bs_stage" || bs_die 1 "cannot create $bs_stage"
	if ! mkdir -p -- "$bs_stage/${bs_rel%/*}" || ! mkdir -m 700 -- "$bs_stage/$bs_rel"; then
		bs_die 1 "cannot create folders in $bs_stage"
	fi
	bs_manifest_write "$bs_stage/$bs_rel/install-manifest.json" "$bs_add" "" || exit 1
	bs_step
	bs_first=${bs_rel%%/*}
	if bs_there "$bs_par/$bs_first"; then
		bs_rmtree "$bs_stage"
		bs_die 1 "$bs_par/$bs_first appeared while installing. Run install.sh again."
	fi
	mv -- "$bs_stage/$bs_first" "$bs_par/$bs_first" || bs_die 1 "cannot move $bs_stage/$bs_first into place"
	bs_step
	rmdir -- "$bs_stage" || :
}

bs_i_mkdirs() {
	IFS=$NL
	set -f
	for bs_d in $BS_I_DIRS; do
		IFS=$BS_OIFS
		if [ ! -d "$bs_d" ]; then
			bs_step
			mkdir -m 755 -- "$bs_d" || bs_die 1 "cannot create $bs_d"
		fi
		IFS=$NL
	done
	set +f
	IFS=$BS_OIFS
}

bs_i_copy() {
	IFS=$NL
	set -f
	for bs_l in $BS_I_FILES; do
		IFS=$BS_OIFS
		bs_src=${bs_l%%	*}
		bs_rest=${bs_l#*	}
		bs_dst=${bs_rest%%	*}
		bs_m=${bs_rest#*	}
		if [ -f "$bs_dst" ] && [ ! -L "$bs_dst" ] && cmp -s -- "$BS_SELF_DIR/$bs_src" "$bs_dst"; then
			chmod "$bs_m" -- "$bs_dst" || bs_die 1 "cannot set the mode of $bs_dst"
		else
			bs_tmpname "$bs_dst"
			bs_step
			rm -f -- "$BS_TN"
			cp -- "$BS_SELF_DIR/$bs_src" "$BS_TN" || bs_die 1 "cannot copy $bs_src"
			chmod "$bs_m" -- "$BS_TN" || bs_die 1 "cannot set the mode of $BS_TN"
			bs_step
			bs_i_clear "$bs_dst"
			mv -f -- "$BS_TN" "$bs_dst" || bs_die 1 "cannot move $bs_src into place"
		fi
		IFS=$NL
	done
	set +f
	IFS=$BS_OIFS
}

# Upgrades: remove what the old install put in the program folder and this one does not have.
bs_i_drop_old() {
	bs_find_linkdirs
	bs_del=
	bs_dirs=
	bs_i=1
	bs_k=
	bs_p=
	while [ "$bs_i" -le "$M_N" ]; do
		eval "bs_k=\$M_K$bs_i"
		case $bs_k in path | file | dir)
			eval "bs_p=\$M_P$bs_i"
			# A path with a control character (a line break) is left alone: the list of entries to
			# drop is one path per line.
			case $bs_p in *[[:cntrl:]]*) bs_p= ;; esac
			case $bs_p in "$BS_PREFIX" | "$BS_PREFIX"/*)
				if [ "$bs_k" = dir ]; then
					case "$NL$BS_I_DIRS" in *"$NL$bs_p$NL"*) ;; *)
						bs_n=0
						bs_t=$bs_p
						while :; do
							case $bs_t in */*) bs_t=${bs_t#*/} bs_n=$((bs_n + 1)) ;; *) break ;; esac
						done
						bs_dirs="$bs_dirs$bs_n $bs_i$NL"
						;;
					esac
				else
					case "$NL$BS_I_FILES" in *"	$bs_p	"*) ;; *)
						if bs_entry_check "$bs_p" && [ "$BS_EC" = ok ]; then
							if [ -L "$BS_ER" ] || [ -f "$BS_ER" ]; then
								bs_step
								rm -f -- "$BS_ER" || bs_die 1 "cannot remove $BS_ER"
							fi
							bs_tmpname "$BS_ER"
							if [ -L "$BS_TN" ] || [ -f "$BS_TN" ]; then
								rm -f -- "$BS_TN"
							fi
							if ! bs_there "$BS_ER"; then
								bs_del="$bs_del$bs_p$NL"
							fi
						elif [ "$BS_EC" = gone ]; then
							bs_del="$bs_del$bs_p$NL"
						fi
						;;
					esac
				fi
				;;
			esac
			;;
		esac
		bs_i=$((bs_i + 1))
	done
	if [ -n "$bs_dirs" ]; then
		for bs_i in $(printf '%s' "$bs_dirs" | sort -rn | cut -d' ' -f2); do
			eval "bs_p=\$M_P$bs_i"
			if bs_entry_check "$bs_p" && [ "$BS_EC" = ok ] && [ -d "$BS_ER" ] && [ ! -L "$BS_ER" ]; then
				bs_step
				rmdir -- "$BS_ER" 2>/dev/null || :
			fi
			if [ "$BS_EC" = gone ] || { [ "$BS_EC" = ok ] && ! bs_there "$BS_ER"; }; then
				bs_del="$bs_del$bs_p$NL"
			fi
		done
	fi
	if [ -n "$bs_del" ]; then
		bs_step
		bs_manifest_write "$BS_MANIFEST" "" "$bs_del" || exit 1
	fi
}

bs_i_unit() {
	bs_want=$(bs_unit_text)
	if [ -f "$BS_UNIT" ] && [ ! -L "$BS_UNIT" ] && [ "$(cat -- "$BS_UNIT")" = "$bs_want" ]; then
		return 0
	fi
	bs_tmpname "$BS_UNIT"
	bs_step
	rm -f -- "$BS_TN"
	(umask 022 && bs_unit_text >"$BS_TN") || bs_die 1 "cannot write $BS_TN"
	chmod 644 -- "$BS_TN" || bs_die 1 "cannot set the mode of $BS_TN"
	bs_step
	bs_i_clear "$BS_UNIT"
	mv -f -- "$BS_TN" "$BS_UNIT" || bs_die 1 "cannot move the service file into place"
}

# Before a file is renamed to $1: a symbolic link there (a recorded file someone replaced) is
# removed, so that mv never follows it into the folder it points to. A folder there is an error.
bs_i_clear() {
	if [ -L "$1" ]; then
		rm -f -- "$1" || bs_die 1 "cannot remove the link $1"
	elif [ -d "$1" ]; then
		bs_tilde "$1"
		bs_die 1 "$BS_T is a folder, so the file cannot be put there. Move it away and run install.sh again."
	fi
}

bs_i_systemd() {
	BS_I_SERVICE=
	if [ "$BS_SD" != 1 ]; then
		BS_I_SERVICE=unreachable
		return 0
	fi
	bs_step
	bs_sysd daemon-reload >/dev/null 2>&1 || bs_i_warn "systemctl --user daemon-reload failed."
	bs_step
	if ! bs_out=$(bs_sysd enable "$BS_UNIT_NAME" 2>&1); then
		bs_err "$bs_out"
		BS_I_SERVICE=enable-failed
		return 0
	fi
	if [ ! -L "$BS_WANTS_LINK" ]; then
		bs_tilde "$BS_WANTS_LINK"
		bs_i_warn "systemd did not make the link $BS_T. Check with: systemctl --user is-enabled $BS_UNIT_NAME"
	fi
	if [ "$BS_OPT_START" = 0 ]; then
		BS_I_SERVICE=enabled
		return 0
	fi
	bs_step
	if ! bs_out=$(bs_sysd start "$BS_UNIT_NAME" 2>&1); then
		bs_err "$bs_out"
		BS_I_SERVICE=start-failed
		return 0
	fi
	BS_I_SERVICE=started
}

# What `bathys home add` may write in the Steam root $1, so it can be recorded first: when an
# account has no shortcuts.vdf yet, the file itself (marked: uninstall.sh removes it only while
# it holds no shortcuts) and a missing config folder. (The backup of an existing shortcuts.vdf is
# recorded by `bathys home add` itself, with its checksum, right before it makes it; a backup
# that is there already is the user's and bathys never writes over it.) Called through
# bs_each_steam_root.
# shellcheck disable=SC2317
bs_i_backup_root() {
	for bs_a in "$1"/userdata/*; do
		if [ ! -d "$bs_a" ] || [ -L "$bs_a" ]; then
			continue
		fi
		case ${bs_a##*/} in '' | *[!0-9]* | 0) continue ;; esac
		# Recorded the way HOME is written (the doctor compares the text).
		bs_ra="$BS_SR_BASE${bs_a#"$1"}"
		bs_plain "$bs_ra" || continue
		bs_v="$bs_a/config/shortcuts.vdf"
		if ! bs_there "$bs_a/config"; then
			bs_bk_add="${bs_bk_add}dir	$bs_ra/config$NL"
			bs_bk_add="${bs_bk_add}vdf	$bs_ra/config/shortcuts.vdf$NL"
		elif [ -d "$bs_a/config" ] && ! bs_there "$bs_v"; then
			bs_bk_add="${bs_bk_add}vdf	$bs_ra/config/shortcuts.vdf$NL"
		fi
	done
}

# Does a shortcuts.vdf in Steam root $1 hold the Home shortcut already (a reinstall or an
# upgrade)? Sets BS_I_HOME_HAD, and adds the files' checksums to BS_I_HOME_FP. Called through
# bs_each_steam_root.
# shellcheck disable=SC2317
bs_i_had_root() {
	for bs_v in "$1"/userdata/*/config/shortcuts.vdf; do
		if [ ! -f "$bs_v" ] || [ -L "$bs_v" ]; then
			continue
		fi
		if bs_vdf_has "$bs_v" 1; then
			BS_I_HOME_HAD=1
		fi
		BS_I_HOME_FP="$BS_I_HOME_FP$(cksum <"$bs_v" 2>/dev/null)$NL"
	done
}

# Before the unit starts: whether the Home shortcut is there already, and the advance records of
# what `bathys home add` may write. This script writes the install manifest only while hostd is
# stopped, because it does not take the lock hostd and bathys hold around their writes
# (install-manifest.lock); a record written while hostd runs could lose one of hostd's.
bs_i_home_record() {
	BS_I_HOME=
	BS_I_HOME_OUT=
	BS_I_HOME_RC=0
	BS_I_HOME_HAD=0
	BS_I_HOME_FP=
	if [ "$BS_OPT_HOME" = 0 ]; then
		BS_I_HOME=skipped
		return 0
	fi
	bs_each_steam_root bs_i_had_root
	BS_I_HOME_HAD0=$BS_I_HOME_HAD
	BS_I_HOME_FP0=$BS_I_HOME_FP
	bs_bk_add=
	bs_each_steam_root bs_i_backup_root
	if [ -n "$bs_bk_add" ]; then
		bs_step
		bs_manifest_write "$BS_MANIFEST" "$bs_bk_add" "" || exit 1
	fi
}

bs_i_home() {
	bs_had=${BS_I_HOME_HAD0:-0}
	bs_fp=${BS_I_HOME_FP0:-}
	if [ -z "$BS_I_HOME" ]; then
		bs_step
		BS_I_HOME_OUT=$("$BS_PREFIX/bin/bathys" home add 2>&1)
		BS_I_HOME_RC=$?
		case $BS_I_HOME_RC in
		0) BS_I_HOME=added ;;
		4) BS_I_HOME=steam-running ;;
		*) BS_I_HOME=failed ;;
		esac
		# The shortcut was there before this run (a reinstall or an upgrade): when bathys changed
		# no shortcuts file, nothing was added, and there is nothing to add later either, also
		# when Steam refused the change.
		if [ "$bs_had" = 1 ]; then
			BS_I_HOME_FP=
			bs_each_steam_root bs_i_had_root
			case $BS_I_HOME in
			steam-running) BS_I_HOME=present ;;
			added) [ "$BS_I_HOME_FP" != "$bs_fp" ] || BS_I_HOME=present ;;
			esac
		fi
	fi
}

bs_i_summary() {
	bs_say ""
	bs_tilde "$BS_PREFIX"
	bs_say "Bathysphere $BS_VERSION is installed in $BS_T"
	case $BS_I_SERVICE in
	started) bs_say "The Bathysphere service is enabled and running." ;;
	enabled)
		bs_say "The Bathysphere service is enabled. It starts at your next login."
		bs_say "To start it now: systemctl --user start $BS_UNIT_NAME"
		;;
	unreachable)
		bs_say "systemd did not answer, so the service is not enabled or started yet."
		bs_say "In your desktop session, run:"
		bs_say "  systemctl --user daemon-reload"
		bs_say "  systemctl --user enable --now $BS_UNIT_NAME"
		;;
	enable-failed)
		bs_say "The service could not be enabled (see above). Try:"
		bs_say "  systemctl --user enable --now $BS_UNIT_NAME"
		;;
	start-failed)
		bs_say "The service is enabled but did not start (see above). See why with:"
		bs_say "  systemctl --user status $BS_UNIT_NAME"
		;;
	esac
	bs_tilde "$BS_PREFIX/bin/bathys"
	bs_cli=$BS_T
	case $BS_I_HOME in
	added)
		bs_say "Added the \"Bathysphere\" shortcut to your Steam library. You see it the next time Steam starts."
		;;
	present)
		bs_say "The \"Bathysphere\" shortcut is already in your Steam library."
		;;
	steam-running)
		bs_say "Steam is running, so the \"Bathysphere\" shortcut was not added."
		bs_say "Quit Steam (in Game Mode: switch to Desktop Mode, then quit Steam), then run:"
		bs_say "  $bs_cli home add"
		;;
	failed)
		bs_say "The \"Bathysphere\" shortcut was not added:"
		if [ -n "$BS_I_HOME_OUT" ]; then
			printf '%s\n' "$BS_I_HOME_OUT" | tr '\001-\011\013-\037\177' '?' | sed 's/^/  /'
		fi
		if [ "$BS_I_HOME_RC" -ge 128 ]; then
			bs_say "  bathys was stopped before it finished (exit code $BS_I_HOME_RC)."
		fi
		bs_say "When that is fixed, run: $bs_cli home add"
		;;
	skipped) bs_say "The Steam shortcut was not added (--no-home). To add it later: $bs_cli home add" ;;
	esac
	if [ -n "$BS_I_WARNINGS" ]; then
		bs_say ""
		bs_say "Warnings:"
		printf '%s' "$BS_I_WARNINGS"
		bs_say "To check your device, run: $bs_cli doctor"
	fi
	bs_say ""
	bs_tilde "$BS_INST_DIR/uninstall.sh"
	bs_say "To remove Bathysphere: bash uninstall.sh (in this folder)"
	bs_say "  or, if you deleted this folder: bash $BS_T"
}

main() {
	BS_OPT_START=1
	BS_OPT_HOME=1
	for bs_a in "$@"; do
		case $bs_a in
		--help | -h)
			bs_usage
			exit 0
			;;
		--no-start) BS_OPT_START=0 ;;
		--no-home) BS_OPT_HOME=0 ;;
		*)
			printf 'Unknown option: %s\n\n' "$bs_a" | tr '\001-\011\013-\037\177' '?' >&2
			bs_usage >&2
			exit 2
			;;
		esac
	done
	bs_init
	umask 022
	bs_say "Bathysphere $BS_VERSION installer"
	bs_i_platform
	bs_env
	bs_i_payload
	bs_say "Checked the download: every file matches PAYLOAD.sha256."
	bs_i_source_note
	bs_m_check="$BS_HOME$NL$BS_PREFIX$NL$BS_CONFIG$NL$BS_STATE"
	if ! BATHYS_M_CHECK=$bs_m_check bs_awk utf8 >/dev/null </dev/null; then
		bs_die 1 "Your home folder or an XDG folder has a name that is not valid UTF-8. Bathysphere cannot record it."
	fi
	bs_systemd_probe
	bs_check_manager_env
	bs_i_load_manifest
	BS_I_FINAL=0
	bs_i_plan
	bs_i_conflicts
	bs_i_space
	bs_i_sandbox_checks

	# Stop the running service before anything changes (upgrades and reinstalls); hostd then
	# cannot write the manifest while this script does. Then look at everything again.
	if [ "$BS_SD" = 1 ] && bs_sysd is-active --quiet "$BS_UNIT_NAME" 2>/dev/null; then
		bs_say "Stopping the running Bathysphere service..."
		bs_step
		bs_sysd stop "$BS_UNIT_NAME" >/dev/null 2>&1 || bs_die 1 "cannot stop $BS_UNIT_NAME. Nothing else was changed."
		bs_i_load_manifest
		bs_i_plan
		bs_i_conflicts
	fi

	bs_tilde "$BS_PREFIX"
	bs_say "Installing into $BS_T ..."
	# A shortcuts backup that an interrupted run moved aside goes back first.
	bs_each_steam_root bs_saved_restore_root
	bs_i_state_dir
	bs_i_load_manifest
	# Upgrades first remove what the old install has and this one does not (also a file that
	# becomes a folder, or the other way round); then the plan is made again, strictly.
	bs_i_drop_old
	bs_i_load_manifest
	BS_I_FINAL=1
	bs_i_plan
	bs_i_conflicts
	bs_step
	bs_manifest_write "$BS_MANIFEST" "$BS_I_ADD" "" || exit 1
	bs_i_load_manifest
	bs_i_mkdirs
	bs_i_copy
	bs_i_unit
	bs_i_home_record
	bs_i_systemd
	bs_i_home
	bs_i_summary
	exit 0
}

main "$@"
