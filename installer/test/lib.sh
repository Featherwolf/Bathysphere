# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck shell=sh
#
# installer/test/lib.sh: helpers for run.sh and cases.sh (sourced). Each case runs in a "world":
# a temporary home folder (its name has a space), XDG_RUNTIME_DIR, a fake systemd state folder,
# a folder outside the home, and a fake /proc/sys and /sys for the sandbox warnings. The scripts
# run from yet another folder, with PATH starting at the fake bin folder.
#
# World variables: W (the world), H (home), R (runtime folder), S (fake systemd), O (outside
# the home), C (working folder), SR (fake system root). W_* change what t_run passes on.
#
# The T_* and W_* variables are shared with run.sh and cases.sh, which shellcheck cannot see
# when it checks this file alone.
# shellcheck disable=SC2034,SC2153

# The case's subshell keeps its own failure flag.
t_fail() {
	printf '    FAIL: %s\n' "$*"
	T_CASE_FAILED=1
}

t_show() {
	sed 's/^/      | /' "$W/out" | head -n "${1:-30}"
}

# Expect exit code $1 from the last t_run.
t_rc() {
	if [ "$RC" != "$1" ]; then
		t_fail "$2: exit code $RC, expected $1"
		t_show 40
	fi
}

t_out() {
	if ! grep -q -F -e "$1" "$W/out"; then
		t_fail "the output lacks: $1"
		t_show
	fi
}

t_no_out() {
	if grep -q -F -e "$1" "$W/out"; then
		t_fail "the output has: $1"
		t_show
	fi
}

t_there() {
	[ -e "$1" ] || [ -L "$1" ] || t_fail "missing: $1"
}

t_gone() {
	if [ -e "$1" ] || [ -L "$1" ]; then
		t_fail "still there: $1"
	fi
}

t_mode() {
	t_m=$(python3 -c 'import os,stat,sys; print(oct(stat.S_IMODE(os.lstat(sys.argv[1]).st_mode))[2:])' "$1" 2>/dev/null)
	[ "$t_m" = "$2" ] || t_fail "mode of $1 is $t_m, expected $2"
}

# Listing of everything in the world that the scripts may touch.
t_snap() {
	python3 "$HERE/helpers/snap.py" "$H" "$R" "$O" "$SR" >"$W/snap.$1"
}

t_same() {
	if ! diff -u "$W/snap.$1" "$W/snap.$2" >"$W/diff.$1.$2"; then
		t_fail "$3: the tree changed ($1 -> $2)"
		head -n 40 "$W/diff.$1.$2" | sed 's/^/      /'
	fi
}

t_build_release() {
	t_d=$2
	rm -rf "$t_d"
	mkdir -p "$t_d"
	while IFS= read -r t_l || [ -n "$t_l" ]; do
		case $t_l in '' | '#'*) continue ;; esac
		mkdir -p "$t_d/$(dirname "$t_l")"
		cp "$INST/$t_l" "$t_d/$t_l"
	done <"$INST/dist-files"
	chmod 755 "$t_d/install.sh" "$t_d/uninstall.sh" "$t_d/bathys-verify-clean" "$t_d/install-helper.sh" "$t_d/uninstall-helper.sh"
	mkdir -p "$t_d/bin" "$t_d/share/bathysphere/web/assets" "$t_d/share/bathysphere/shim" "$t_d/share/bathysphere/l3" "$t_d/LICENSES"
	cp "$HERE/fakes/bathys" "$t_d/bin/bathys"
	cp "$HERE/fakes/bathys-hostd" "$t_d/bin/bathys-hostd"
	printf '#!/bin/sh\nexit 0\n' >"$t_d/bin/bathys-sandbox"
	printf '#!/bin/sh\nexit 0\n' >"$t_d/bin/bathys-overlay"
	printf '#!/bin/sh\necho bathys-helper %s\n' "$1" >"$t_d/bin/bathys-helper"
	chmod 755 "$t_d"/bin/*
	printf '\000asm\001\000\000\000%s' "$1" >"$t_d/share/bathysphere/runtime.wasm"
	printf '\000asm\001\000\000\000media' >"$t_d/share/bathysphere/media.wasm"
	printf '<!doctype html><title>Bathysphere %s</title>\n' "$1" >"$t_d/share/bathysphere/web/index.html"
	printf 'console.log(1)\n' >"$t_d/share/bathysphere/shim/shim.js"
	printf '{"version": 1}\n' >"$t_d/share/bathysphere/media-groups.json"
	if [ "$3" = 1 ]; then
		printf 'old\n' >"$t_d/share/bathysphere/web/assets/app 1.js"
		printf 'l3\n' >"$t_d/share/bathysphere/shim/shim-l3.js"
		mkdir -p "$t_d/share/bathysphere/web/old"
		printf 'x\n' >"$t_d/share/bathysphere/web/old/gone.css"
		t_py=3.14
	else
		printf 'new\n' >"$t_d/share/bathysphere/web/assets/app 2.js"
		printf 'l3 v2\n' >"$t_d/share/bathysphere/shim/shim-l3.js"
		t_py=3.15
	fi
	# The Python's layout (SPEC §5.5): a program outside bin/ and a folder that is empty.
	mkdir -p "$t_d/share/bathysphere/python/bin" "$t_d/share/bathysphere/python/lib/python$t_py/lib-dynload"
	printf '#!/bin/sh\nexit 0\n' >"$t_d/share/bathysphere/python/bin/python$t_py"
	printf 'zip\n' >"$t_d/share/bathysphere/python/lib/python3${t_py#3.}.zip"
	cp "$REPO/LICENSES/GPL-2.0-or-later.txt" "$t_d/LICENSES/"
	printf '%s\n' "$1" >"$t_d/VERSION"
	t_payload "$t_d"
}

t_payload() {
	(cd "$1" && find . -type f ! -name PAYLOAD.sha256 | sed 's|^\./||' | LC_ALL=C sort | while IFS= read -r t_f; do
		sha256sum -- "$t_f"
	done) >"$T/payload.tmp"
	mv "$T/payload.tmp" "$1/PAYLOAD.sha256"
}

# A copy of a release, to change it.
t_copy_release() {
	rm -rf "$2"
	mkdir -p "$2"
	cp -R "$1/." "$2/"
}

t_new_world() {
	W="$T/w/$T_CASE.$T_SHN"
	if [ -e "$W" ]; then
		chmod -R u+rwx "$W" 2>/dev/null
		rm -rf "$W"
	fi
	mkdir -p "$W"
	H="$W/my home"
	R="$W/run"
	S="$W/systemd"
	O="$W/outside"
	C="$W/cwd dir"
	SR="$W/sysroot"
	mkdir "$H" "$S" "$O" "$C"
	mkdir -m 700 "$R"
	: >"$R/gamescope-0"
	printf 'DISPLAY=:0\n' >"$R/gamescope-environment"
	printf 'victim\n' >"$O/victim"
	mkdir -p "$O/dir"
	printf 'outside file\n' >"$O/dir/f"
	mkdir -p "$SR/sys/kernel/security" "$SR/proc/sys/user" "$SR/proc/sys/kernel"
	printf 'capability,landlock,lockdown,yama,bpf\n' >"$SR/sys/kernel/security/lsm"
	printf '1\n' >"$SR/proc/sys/kernel/unprivileged_userns_clone"
	printf '63000\n' >"$SR/proc/sys/user/max_user_namespaces"
	W_HOME=$H
	W_PATH=$T_FAKEPATH
	W_XDG_CONFIG=
	W_XDG_DATA=
	W_XDG_STATE=
	W_XDG_CACHE=
	W_KILL=
	W_RUNTIME=$R
	W_ROOT=
	W_BPREFIX=
	W_BHOME=
}

# A home like a Steam Deck's: Steam with one user and one shortcut, some files of the user,
# old reports.
t_populate() {
	mkdir -p "$H/.local/share/Steam/userdata/12345678/config" "$H/.local/state" "$H/.config" "$H/.cache" \
		"$H/Documents" "$H/bathysphere-reports" "$H/.steam"
	ln -s "$H/.local/share/Steam" "$H/.steam/steam"
	printf '\000shortcuts\000\0000\000\001AppName\000My Game\000\001Exe\000"/usr/bin/mygame"\000\001LaunchOptions\000%%command%%\000\010\010\010' \
		>"$H/.local/share/Steam/userdata/12345678/config/shortcuts.vdf"
	printf 'notes\n' >"$H/Documents/notes.txt"
	printf 'report\n' >"$H/bathysphere-reports/bathys-report-v0.tar.gz"
}

t_vdf() {
	printf '%s' "$H/.local/share/Steam/userdata/12345678/config/shortcuts.vdf"
}

# The paths the world's settings give.
t_paths() {
	T_STATE=${W_XDG_STATE:-$H/.local/state}/bathysphere
	T_DATA=${W_XDG_DATA:-$H/.local/share}/bathysphere
	T_CACHE=${W_XDG_CACHE:-$H/.cache}/bathysphere
	T_CONFIG=${W_XDG_CONFIG:-$H/.config}
	T_MANIFEST=$T_STATE/install-manifest.json
	T_UNIT=$T_CONFIG/systemd/user/bathysphere-hostd.service
	T_LINK=$T_CONFIG/systemd/user/graphical-session.target.wants/bathysphere-hostd.service
	T_PREFIX=$H/.local/lib/bathysphere
	T_UNINST=$T_PREFIX/share/bathysphere/installer/uninstall.sh
}

# Run a script with the case's shell: t_run SCRIPT [ARG...]. Output in $W/out, status in RC.
t_run() {
	# No exec: when the script is killed, this subshell's "Killed" notice goes to $W/out.
	# (Do not wrap this in { ...; } 2>/dev/null: dash then drops the redirections below.)
	(
		cd "$C" || exit 99
		unset BATHYS_PREFIX BATHYS_HOME XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME \
			BATHYS_INSTALLER_TEST_KILL_AT XDG_RUNTIME_DIR
		if [ "$W_HOME" = "<unset>" ]; then
			unset HOME
		else
			HOME=$W_HOME
			export HOME
		fi
		PATH=$W_PATH
		FAKE_SYSTEMD=$S
		BATHYS_INSTALLER_TEST_SYSROOT=$SR
		export PATH FAKE_SYSTEMD BATHYS_INSTALLER_TEST_SYSROOT
		if [ -n "$W_RUNTIME" ]; then
			XDG_RUNTIME_DIR=$W_RUNTIME
			export XDG_RUNTIME_DIR
		fi
		if [ -n "$W_XDG_CONFIG" ]; then
			XDG_CONFIG_HOME=$W_XDG_CONFIG
			export XDG_CONFIG_HOME
		fi
		if [ -n "$W_XDG_DATA" ]; then
			XDG_DATA_HOME=$W_XDG_DATA
			export XDG_DATA_HOME
		fi
		if [ -n "$W_XDG_STATE" ]; then
			XDG_STATE_HOME=$W_XDG_STATE
			export XDG_STATE_HOME
		fi
		if [ -n "$W_XDG_CACHE" ]; then
			XDG_CACHE_HOME=$W_XDG_CACHE
			export XDG_CACHE_HOME
		fi
		if [ -n "$W_KILL" ]; then
			BATHYS_INSTALLER_TEST_KILL_AT=$W_KILL
			export BATHYS_INSTALLER_TEST_KILL_AT
		fi
		if [ -n "$W_BPREFIX" ]; then
			BATHYS_PREFIX=$W_BPREFIX
			export BATHYS_PREFIX
		fi
		if [ -n "$W_BHOME" ]; then
			BATHYS_HOME=$W_BHOME
			export BATHYS_HOME
		fi
		if [ -n "$W_ROOT" ]; then
			unshare --user --map-root-user "$T_SH" "$@"
			exit
		fi
		"$T_SH" "$@"
	) >"$W/out" 2>&1 </dev/null
	RC=$?
}

# Processes with name $1 in this test's PID namespace (all of them are the test's).
t_count() {
	t_n=0
	for t_p in /proc/[0-9]*; do
		t_c=
		{ IFS= read -r t_c <"$t_p/comm"; } 2>/dev/null || continue
		if [ "$t_c" = "$1" ]; then
			t_s=
			{ t_s=$(grep '^State:' "$t_p/status"); } 2>/dev/null
			case $t_s in *Z*) continue ;; esac
			t_n=$((t_n + 1))
		fi
	done
	echo "$t_n"
}

t_kill_named() {
	for t_p in /proc/[0-9]*; do
		t_c=
		{ IFS= read -r t_c <"$t_p/comm"; } 2>/dev/null || continue
		if [ "$t_c" = "$1" ]; then
			kill -KILL "${t_p#/proc/}" 2>/dev/null
		fi
	done
}

t_cleanup_world() {
	t_kill_named bathys-hostd
	t_kill_named steam
	rm -f "$S/pid"
}

t_start_steam() {
	"$T/steambin/steam" 3600 >/dev/null 2>&1 &
	T_STEAM_PID=$!
	t_i=0
	while [ "$(t_count steam)" = 0 ] && [ "$t_i" -lt 50 ]; do
		sleep 0.1
		t_i=$((t_i + 1))
	done
}

t_stop_steam() {
	kill -KILL "$T_STEAM_PID" 2>/dev/null
	wait "$T_STEAM_PID" 2>/dev/null
}

t_unit_text() {
	printf '%s\n' '[Unit]' 'Description=Bathysphere host' 'After=graphical-session.target' 'PartOf=graphical-session.target' \
		'StartLimitIntervalSec=300' 'StartLimitBurst=6' '' '[Service]' 'ExecStart=%h/.local/lib/bathysphere/bin/bathys-hostd' \
		'Restart=on-failure' 'RestartSec=2' '' '[Install]' 'WantedBy=graphical-session.target'
}

# The unit must say exactly what SPEC §2 says, and no more.
t_check_unit() {
	t_unit_text >"$W/unit.expected"
	if ! cmp -s "$W/unit.expected" "$1"; then
		t_fail "the unit text differs from SPEC §2"
		diff -u "$W/unit.expected" "$1" | sed 's/^/      /' | head -n 30
	fi
	if grep -q -e RequiredBy -e EnvironmentFile "$1"; then
		t_fail "the unit has RequiredBy= or EnvironmentFile="
	fi
}

# The folders of a system below the world's root (SR), and the root helper's paths there.
t_sysroot() {
	mkdir -p "$SR/etc/systemd/system/sockets.target.wants" "$SR/etc/pam.d" "$SR/var/lib" "$SR/run"
	chmod 755 "$SR" "$SR/etc" "$SR/etc/systemd" "$SR/etc/systemd/system" "$SR/etc/systemd/system/sockets.target.wants" \
		"$SR/etc/pam.d" "$SR/var" "$SR/var/lib" "$SR/run"
	T_HDIR="$SR/var/lib/bathysphere-helper"
	T_HBIN="$T_HDIR/bathys-helper"
	T_HSERVICE="$SR/etc/systemd/system/bathysphere-helper.service"
	T_HSOCKET="$SR/etc/systemd/system/bathysphere-helper.socket"
	T_HLINK="$SR/etc/systemd/system/sockets.target.wants/bathysphere-helper.socket"
	T_HPAM="$SR/etc/pam.d/bathysphere-helper"
	T_HSOCK="$SR/run/bathysphere-helper.sock"
}

# The helper's units and PAM file must say exactly what SPEC §12 says, root's and 0644 each.
t_check_helper() {
	t_hc='# Bathysphere root helper: written by install-helper.sh, removed by uninstall-helper.sh.'
	printf '%s\n' "$t_hc" '[Unit]' 'Description=Bathysphere root helper' '' '[Service]' \
		'ExecStart=/var/lib/bathysphere-helper/bathys-helper' \
		'CapabilityBoundingSet=CAP_AUDIT_WRITE CAP_DAC_READ_SEARCH CAP_SYS_ADMIN CAP_SYS_PTRACE' 'NoNewPrivileges=yes' \
		'ProtectSystem=strict' 'ReadWritePaths=/var/lib/bathysphere-helper' 'RuntimeDirectory=bathysphere-helper' \
		'RuntimeDirectoryMode=0700' 'ProtectHome=yes' 'PrivateTmp=yes' \
		'PrivateDevices=yes' 'PrivateNetwork=yes' 'ProtectKernelTunables=yes' 'ProtectKernelModules=yes' \
		'ProtectKernelLogs=yes' 'ProtectControlGroups=yes' 'ProtectClock=yes' 'ProtectHostname=yes' \
		'RestrictAddressFamilies=AF_UNIX AF_NETLINK' 'RestrictNamespaces=yes' 'RestrictRealtime=yes' \
		'RestrictSUIDSGID=yes' 'LockPersonality=yes' 'MemoryDenyWriteExecute=yes' 'SystemCallArchitectures=native' \
		'SystemCallFilter=@system-service' 'SystemCallErrorNumber=EPERM' 'UMask=0077' >"$W/hservice.expected"
	printf '%s\n' "$t_hc" '[Unit]' 'Description=Bathysphere root helper socket' '' '[Socket]' \
		'ListenStream=/run/bathysphere-helper.sock' 'SocketMode=0666' 'Accept=no' '' '[Install]' \
		'WantedBy=sockets.target' >"$W/hsocket.expected"
	printf '%s\n' "$t_hc" 'auth required pam_unix.so' 'account required pam_unix.so' >"$W/hpam.expected"
	for t_hf in "$T_HSERVICE:hservice" "$T_HSOCKET:hsocket" "$T_HPAM:hpam"; do
		if ! cmp -s "$W/${t_hf##*:}.expected" "${t_hf%:*}"; then
			t_fail "${t_hf%:*} differs from SPEC §12"
			diff -u "$W/${t_hf##*:}.expected" "${t_hf%:*}" | sed 's/^/      /' | head -n 20
		fi
		t_mode "${t_hf%:*}" 644
	done
}

# What hostd does while it runs: plugins (a read-only version folder and the current link),
# plugin data with links that point outside, the media cache, state, and the debug flag it
# records in the install manifest before it creates it.
t_hostd_data() {
	t_paths
	t_pd="$T_DATA/plugins/io.example.one/1.0.0"
	mkdir -p "$t_pd/assets" "$T_DATA/plugin-data/io.example.one/files/sub"
	printf '{"id": "io.example.one"}\n' >"$t_pd/manifest.json"
	printf 'png' >"$t_pd/assets/icon.png"
	chmod 444 "$t_pd/manifest.json" "$t_pd/assets/icon.png"
	chmod 555 "$t_pd/assets" "$t_pd"
	ln -s 1.0.0 "$T_DATA/plugins/io.example.one/current"
	printf '{"a": 1}\n' >"$T_DATA/plugin-data/io.example.one/storage.json"
	ln -s "$O/victim" "$T_DATA/plugin-data/io.example.one/files/link-to-outside"
	ln -s "$O/dir" "$T_DATA/plugin-data/io.example.one/files/sub/dirlink"
	mkdir -p "$T_CACHE/media/io.example.one"
	printf 'img' >"$T_CACHE/media/io.example.one/a.png"
	printf '{"enabled": []}\n' >"$T_STATE/state.json"
	mkdir -p "$T_STATE/steam"
	t_flag="$H/.local/share/Steam/.cef-enable-remote-debugging"
	python3 "$HERE/helpers/mf.py" hostd-add "$T_MANIFEST" "$t_flag" || t_fail "could not record the debug flag"
	: >"$t_flag"
	printf '{"created": ["%s"]}\n' "$t_flag" >"$T_STATE/steam/debug-flag.json"
}

t_manifest_ok() {
	t_paths
	if ! jq -e . "$T_MANIFEST" >/dev/null 2>&1 && ! python3 "$HERE/helpers/mf.py" check "$T_MANIFEST" >/dev/null 2>&1; then
		t_fail "the install manifest is not valid"
		return
	fi
	if ! python3 "$HERE/helpers/mf.py" check "$T_MANIFEST" >"$W/mfcheck" 2>&1; then
		t_fail "the install manifest has duplicates: $(cat "$W/mfcheck")"
	fi
	if ! python3 "$HERE/helpers/mf.py" outside "$T_MANIFEST" "$H" "$R" >"$W/mfoutside" 2>&1; then
		t_fail "manifest entries outside the home folder: $(cat "$W/mfoutside")"
	fi
}

t_mf_count() {
	python3 "$HERE/helpers/mf.py" check "$1" 2>/dev/null
}
