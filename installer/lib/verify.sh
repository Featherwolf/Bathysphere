# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck shell=sh
#
# lib/verify.sh: the checks of bathys-verify-clean (SPEC §9.4; tester kit check K2). uninstall.sh
# runs the same checks when it is done. Sourced after lib/common.sh. Read-only: nothing here
# creates, changes or removes anything.
#
# Each result is one line "<status><TAB><id><TAB><path><TAB><message>" in BS_VC_LINES, where
# status is pass, fail (something is left), kept (left on purpose: your data, reports, a folder
# that now holds other files), warn or skip. Paths are shown with ~ and without control
# characters, so a line never holds a tab or a line break of its own.

bs_vc_add() {
	BS_VC_LINES="$BS_VC_LINES$1	$2	$3	$4$NL"
	case $1 in
	fail)
		BS_VC_FAIL=$((BS_VC_FAIL + 1))
		if [ "$2" != shortcut ]; then
			BS_VC_FAIL_NOSC=$((BS_VC_FAIL_NOSC + 1))
		fi
		;;
	esac
}

bs_vc_simple() {
	bs_tilde "$3"
	if bs_there "$3"; then
		bs_vc_add fail "$1" "$BS_T" "$2"
	else
		bs_vc_add pass "$1" "$BS_T" "gone"
	fi
}

# A data, state or cache folder: kept on purpose unless $4 (strict) is 1.
bs_vc_data() {
	bs_tilde "$3"
	if bs_there "$3"; then
		if [ "$4" = 1 ]; then
			bs_vc_add fail "$1" "$BS_T" "$2 is still there"
		else
			bs_vc_add kept "$1" "$BS_T" "$2 (kept)"
		fi
	else
		bs_vc_add pass "$1" "$BS_T" "gone"
	fi
}

bs_vc_entries() {
	bs_find_linkdirs
	bs_vi=1
	bs_vk=
	bs_vd=
	bs_vp=
	while [ "$bs_vi" -le "$M_N" ]; do
		eval "bs_vk=\$M_K$bs_vi"
		eval "bs_vd=\${M_D$bs_vi-}"
		case $bs_vk in
		unknown)
			bs_vc_add warn entry "" "the install manifest has an entry this version does not know: $bs_vd"
			;;
		path | file | dir)
			eval "bs_vp=\$M_P$bs_vi"
			if ! bs_entry_check "$bs_vp"; then
				bs_vc_add warn entry "$bs_vd" "not checked: $BS_EC"
			elif [ "$BS_EC" = ok ] && bs_there "$BS_ER"; then
				bs_vh=
				eval "bs_vx=\${M_X$bs_vi-}"
				eval "bs_vh=\${M_H$bs_vi-}"
				if [ -n "$bs_vx" ] || [ "${bs_vp##*/}" = shortcuts.vdf ]; then
					if [ "$bs_vx" = "$BS_UNCHANGED_MARK" ]; then
						if bs_unchanged "$BS_ER" "$bs_vh"; then
							bs_vc_add fail entry "$bs_vd" "a file Bathysphere made (as it made it) is still there"
						else
							bs_vc_add kept entry "$bs_vd" "Bathysphere made this file, but it was changed since, so it stays"
						fi
					elif [ "$bs_vx" != "$BS_VDF_MARK" ]; then
						bs_vc_add warn entry "$bs_vd" "not checked: the install manifest has no rule to remove it"
					elif bs_vdf_empty "$BS_ER"; then
						bs_vc_add fail entry "$bs_vd" "an empty Steam shortcuts file that Bathysphere made is still there"
					else
						bs_vc_add kept entry "$bs_vd" "Bathysphere made this Steam shortcuts file, but it now holds your shortcuts, so it stays"
					fi
				elif [ "${bs_vp##*/}" = "$BS_FLAG_NAME" ] && bs_decky; then
					bs_vc_add kept debug-flag "$bs_vd" "Steam's debug flag, kept because Decky Loader uses it"
				elif [ -L "$BS_ER" ] && [ "$bs_vk" = dir ]; then
					bs_vc_add warn entry "$bs_vd" "a folder Bathysphere made was replaced by a symbolic link; it was left alone"
				elif [ "$bs_vk" = file ] && [ ! -L "$BS_ER" ] && [ ! -f "$BS_ER" ]; then
					bs_vc_add warn entry "$bs_vd" "recorded as a file, but it is a folder or a special file, so Bathysphere did not make it"
				elif [ -d "$BS_ER" ] && [ ! -L "$BS_ER" ] && [ "$bs_vk" != file ]; then
					if bs_dir_empty "$BS_ER"; then
						bs_vc_add fail entry "$bs_vd" "an empty folder Bathysphere made is still there"
					else
						case $bs_vp in
						"$BS_PREFIX" | "$BS_PREFIX"/* | "$BS_RUNTIME" | "$BS_RUNTIME"/*)
							bs_vc_add fail entry "$bs_vd" "a folder Bathysphere made still holds files"
							;;
						*)
							bs_vc_add kept entry "$bs_vd" "a folder Bathysphere made; it now holds other files, so it stays"
							;;
						esac
					fi
				else
					bs_vc_add fail entry "$bs_vd" "still there"
				fi
			fi
			if [ "$BS_EC" = ok ] && [ "$bs_vk" != dir ]; then
				bs_tmpname "$BS_ER"
				if bs_there "$BS_TN"; then
					bs_vc_add fail entry "$bs_vd" "a temporary copy of it is still there (${BS_TN##*/})"
				fi
			fi
			;;
		esac
		bs_vi=$((bs_vi + 1))
	done
}

# Is $1 one of the debug flags Bathysphere recorded (the manifest or hostd's own record)?
bs_vc_flag_recorded() {
	bs_recorded "$1" && return 0
	bs_vfi=1
	bs_vfp=
	while [ "$bs_vfi" -le "${F_N:-0}" ]; do
		eval "bs_vfp=\$F_P$bs_vfi"
		[ "$bs_vfp" = "$1" ] && return 0
		bs_vfi=$((bs_vfi + 1))
	done
	return 1
}

bs_vc_flag_at() {
	bs_realdir "$1" || return 0
	bs_vf="$BS_RD/$BS_FLAG_NAME"
	case "$NL$bs_vc_flag_seen$NL" in *"$NL$bs_vf$NL"*) return 0 ;; esac
	bs_vc_flag_seen="$bs_vc_flag_seen$NL$bs_vf"
	bs_there "$bs_vf" || return 0
	bs_tilde "$bs_vf"
	if bs_vc_flag_recorded "$bs_vf" || bs_vc_flag_recorded "$1/$BS_FLAG_NAME"; then
		if bs_decky; then
			bs_vc_add kept debug-flag "$BS_T" "Steam's debug flag, made by Bathysphere, kept because Decky Loader uses it"
		else
			bs_vc_add fail debug-flag "$BS_T" "Steam's debug flag, made by Bathysphere, is still there"
		fi
	elif bs_decky; then
		bs_vc_add kept debug-flag "$BS_T" "Steam's debug flag; Decky Loader uses it"
	else
		bs_vc_add warn debug-flag "$BS_T" "Steam's debug flag is there, but Bathysphere has no record of making it (Decky Loader or you may have made it)"
	fi
	BS_VC_FLAGS=$((BS_VC_FLAGS + 1))
}

# The places hostd puts the flag (bathys-steam DebugFlag::locations).
bs_vc_flags() {
	bs_vc_flag_seen=
	BS_VC_FLAGS=0
	for bs_vfd in "$BS_HOME/.steam/steam" "$BS_HOME/.local/share/Steam"; do
		if [ -d "$bs_vfd" ]; then
			bs_vc_flag_at "$bs_vfd"
			break
		fi
	done
	if [ -d "$BS_HOME/$BS_FLATPAK/data/Steam" ]; then
		bs_vc_flag_at "$BS_HOME/$BS_FLATPAK/data/Steam"
	fi
	if [ "$BS_VC_FLAGS" = 0 ]; then
		bs_vc_add pass debug-flag "" "no Steam debug flag"
	fi
}

# Called through bs_each_steam_root.
# shellcheck disable=SC2317
bs_vc_root() {
	for bs_vs in "$1"/userdata/*/config/shortcuts.vdf; do
		[ -f "$bs_vs" ] || continue
		BS_VC_VDFS=$((BS_VC_VDFS + 1))
		bs_tilde "$bs_vs"
		if bs_vdf_has "$bs_vs" 0; then
			bs_vc_add fail shortcut "$BS_T" "a Bathysphere shortcut is still in this Steam shortcuts file"
			BS_VC_SC=$((BS_VC_SC + 1))
		fi
		bs_vb="$bs_vs$BS_BACKUP_SUFFIX"
		if [ -f "$bs_vb" ] && ! bs_backup_recorded "$bs_vb" "$1"; then
			bs_tilde "$bs_vb"
			bs_vc_add kept shortcut-backup "$BS_T" "a copy of your Steam shortcuts that was there before Bathysphere was installed; it was kept as it was"
		fi
	done
	for bs_vk in "$1"/userdata/*/config/"shortcuts.vdf$BS_BACKUP_SUFFIX$BS_SAVED_SUFFIX"; do
		if bs_there "$bs_vk"; then
			bs_tilde "$bs_vk"
			bs_vc_add fail shortcut-backup "$BS_T" "your copy of the Steam shortcuts was moved aside by a run that did not finish; run uninstall.sh again to put it back"
		fi
	done
	bs_steam_tmps bs_vc_tmp "$1"
}

# shellcheck disable=SC2317
bs_vc_tmp() {
	bs_tilde "$1"
	bs_vc_add fail steam-temp "$BS_T" "a temporary file that an interrupted 'bathys home' left next to Steam's shortcuts"
}

bs_vc_steam() {
	BS_VC_VDFS=0
	BS_VC_SC=0
	bs_each_steam_root bs_vc_root
	if [ "$BS_VC_SC" = 0 ]; then
		bs_vc_add pass shortcut "" "no Bathysphere shortcut in Steam ($BS_VC_VDFS shortcuts files checked)"
	fi
}

bs_vc_staging() {
	bs_vsd=${BS_STATE%/*}
	while :; do
		if bs_there "$bs_vsd/$BS_STAGE_NAME"; then
			bs_tilde "$bs_vsd/$BS_STAGE_NAME"
			bs_vc_add fail staging "$BS_T" "a folder left by an interrupted install"
		fi
		case $bs_vsd in "$BS_HOME" | "$BS_HOME_REAL" | /) break ;; esac
		case $bs_vsd in */*) ;; *) break ;; esac
		bs_vsd=${bs_vsd%/*}
		[ -n "$bs_vsd" ] || break
	done
}

bs_vc_artwork() {
	for bs_vl in "$BS_DATA"/plugin-data/*/artwork-backup/ledger.json; do
		[ -f "$bs_vl" ] || continue
		bs_vn=$(bs_awk ledger <"$bs_vl")
		case $bs_vn in
		0) ;;
		error)
			bs_tilde "$bs_vl"
			bs_vc_add warn artwork "$BS_T" "a plugin's artwork record cannot be read"
			;;
		*)
			bs_tilde "${bs_vl%/artwork-backup/ledger.json}"
			bs_vc_add warn artwork "$BS_T" "a plugin changed $bs_vn artwork image(s) in Steam; your original images are saved in this folder"
			;;
		esac
	done
}

# Run every check. $1 = 1: data, state and cache must be gone too (uninstall without
# --keep-data). The manifest entries come from M_* (load them first, or set M_N=0).
bs_verify() {
	BS_VC_LINES=
	BS_VC_FAIL=0
	BS_VC_FAIL_NOSC=0
	bs_vc_simple prefix "the program folder is still there" "$BS_PREFIX"
	bs_vc_simple unit "the service file is still there" "$BS_UNIT"
	BS_VC_LINKS=0
	for bs_vf in "$BS_UNIT_DIR"/*.wants/"$BS_UNIT_NAME" "$BS_UNIT_DIR"/*.requires/"$BS_UNIT_NAME"; do
		if bs_there "$bs_vf"; then
			bs_tilde "$bs_vf"
			bs_vc_add fail unit-link "$BS_T" "the service is still enabled here"
			BS_VC_LINKS=1
		fi
	done
	if [ "$BS_VC_LINKS" = 0 ]; then
		bs_vc_add pass unit-link "" "the service is not enabled"
	fi
	if [ "$BS_SD" = 1 ]; then
		if bs_sysd cat "$BS_UNIT_NAME" >/dev/null 2>&1; then
			bs_vc_add fail systemd "" "systemd still knows $BS_UNIT_NAME (try: systemctl --user daemon-reload)"
		else
			bs_vc_add pass systemd "" "systemd does not know $BS_UNIT_NAME"
		fi
	else
		bs_vc_add skip systemd "" "systemd --user did not answer, so it was not asked about $BS_UNIT_NAME"
	fi
	bs_procs "bathys-hostd bathys-sandbox"
	if [ -n "$BS_PIDS" ]; then
		bs_vc_add fail processes "" "Bathysphere is still running (process ids $BS_PIDS)"
	else
		bs_vc_add pass processes "" "no bathys-hostd or bathys-sandbox process"
	fi
	if [ -n "$BS_RUNTIME" ]; then
		bs_vc_simple runtime "the runtime folder is still there" "$BS_RUNTIME"
	else
		bs_vc_add skip runtime "" "XDG_RUNTIME_DIR is not set and /run/user/$BS_UID does not exist"
	fi
	bs_vc_data data "your plugins and their data" "$BS_DATA" "$1"
	bs_vc_data state "settings, logs and the install record" "$BS_STATE" "$1"
	bs_vc_data cache "cached images" "$BS_CACHE" "$1"
	bs_vc_staging
	bs_vc_entries
	bs_vc_flags
	bs_vc_steam
	if [ -d "$BS_DATA" ]; then
		bs_vc_artwork
	fi
	for bs_vf in "$BS_HOME"/.local/share/gamescope/reshade/Shaders/bathys-probe-*.fx; do
		if bs_there "$bs_vf"; then
			bs_tilde "$bs_vf"
			bs_vc_add fail probe "$BS_T" "a test shader from a tester kit is still there"
		fi
	done
	if bs_there "$BS_REPORTS"; then
		bs_vc_add kept reports "$BS_TILDE/bathysphere-reports" "doctor reports; they are never removed"
	fi
	[ "$BS_VC_FAIL" = 0 ]
}

# Print the results: $1 = text or json, $2 = what the manifest was (for the JSON header).
bs_verify_print() {
	if [ "$1" = json ]; then
		printf '%s' "$BS_VC_LINES" | BATHYS_VC_VERSION=$BS_VERSION BATHYS_VC_STRICT=${BS_VC_STRICT:-0} \
			BATHYS_VC_MANIFEST=$2 bs_awk report
		return
	fi
	for bs_vg in fail kept warn; do
		bs_vh=0
		IFS=$NL
		set -f
		for bs_vline in $BS_VC_LINES; do
			bs_vst=${bs_vline%%	*}
			[ "$bs_vst" = "$bs_vg" ] || continue
			bs_vrest=${bs_vline#*	}
			bs_vrest=${bs_vrest#*	}
			bs_vpath=${bs_vrest%%	*}
			bs_vmsg=${bs_vrest#*	}
			if [ "$bs_vh" = 0 ]; then
				case $bs_vg in
				fail) printf '%s\n' "Left behind:" ;;
				kept) printf '%s\n' "Kept:" ;;
				warn) printf '%s\n' "Warnings:" ;;
				esac
				bs_vh=1
			fi
			if [ -n "$bs_vpath" ]; then
				printf '  - %s: %s\n' "$bs_vpath" "$bs_vmsg"
			else
				printf '  - %s\n' "$bs_vmsg"
			fi
		done
		set +f
		IFS=$BS_OIFS
	done
	if [ "$BS_VC_FAIL" = 0 ]; then
		printf '%s\n' "Nothing left."
	else
		printf '%s\n' "Something is left. See \"Left behind\" above."
	fi
}
