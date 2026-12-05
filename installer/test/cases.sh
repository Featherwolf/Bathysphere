# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck shell=sh
#
# installer/test/cases.sh: the install, uninstall and verify-clean cases (sourced by run.sh).
# Each c_<name> runs in its own subshell with T_SH set to the shell under test; it fails by
# calling t_fail. REL1 and REL2 are fake releases 0.1.0 and 0.2.0 (0.2.0 drops two files and a
# folder and adds one file).
#
# The T_* variables come from lib.sh and run.sh (shellcheck cannot see that from this file).
# shellcheck disable=SC2034,SC2153

T_CASES="fresh bare_home reinstall upgrade foreign root bad_payload kill_install kill_upgrade
kill_uninstall kill_bare manifest_forms corrupt hostile keep_data dry_run steam_running
steam_at_install systemd_down manager_env home_checks platform xdg_custom usage decky artwork
installed_copy flags warnings accounts backup_kept linked_config symlink_targets shell_options
runtime_dir cli_interrupted reports_link newline_entry novdf steam_elsewhere type_change cdpath
verify_leftovers slow_hostd kill_backup home_present backup_recorded source_note every_root helper
helper_user helper_planted helper_kill helper_fail helper_selinux"

TL='~'

MF() {
	python3 "$HERE/helpers/mf.py" "$@"
}

# Install, check the result in detail, simulate hostd, uninstall: the tree is as before.
c_fresh() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_out "Bathysphere 0.1.0 is installed in ~/.local/lib/bathysphere"
	t_out "Added the \"Bathysphere\" shortcut"
	t_out "The Bathysphere service is enabled and running."
	t_no_out "Warnings:"
	for f in bin/bathys bin/bathys-hostd bin/bathys-sandbox bin/bathys-overlay; do
		t_mode "$T_PREFIX/$f" 755
	done
	t_gone "$T_PREFIX/bin/bathys-helper"
	t_mode "$T_PREFIX/share/bathysphere/runtime.wasm" 644
	t_mode "$T_PREFIX/share/bathysphere/web/assets/app 1.js" 644
	t_there "$T_PREFIX/share/bathysphere/l3"
	t_mode "$T_PREFIX/share/bathysphere/python/bin/python3.14" 755
	t_mode "$T_PREFIX/share/bathysphere/python/lib/python314.zip" 644
	MF has "$T_MANIFEST" "$T_PREFIX/share/bathysphere/python/lib/python3.14/lib-dynload" || t_fail "the empty lib-dynload is not recorded"
	t_mode "$T_UNINST" 755
	t_there "$T_PREFIX/share/bathysphere/installer/lib/manifest.awk"
	t_check_unit "$T_UNIT"
	[ -L "$T_LINK" ] || t_fail "the service is not enabled (no $T_LINK)"
	t_mode "$T_MANIFEST" 600
	t_mode "$T_STATE" 700
	t_manifest_ok
	MF has "$T_MANIFEST" "$T_PREFIX/bin/bathys" || t_fail "bin/bathys is not recorded"
	MF has "$T_MANIFEST" "$T_LINK" || t_fail "the enable link is not recorded"
	MF has "$T_MANIFEST" "$T_UNIT" || t_fail "the unit is not recorded"
	jq -e 'map(select(.shortcut)) | length == 1' "$T_MANIFEST" >/dev/null || t_fail "the Home shortcut is not recorded"
	[ "$(t_count bathys-hostd)" = 1 ] || t_fail "hostd is not running"
	tr '\000' '\n' <"$(t_vdf)" | grep -q -e '--bathys-shortcut=home' || t_fail "no Home shortcut in shortcuts.vdf"
	t_names=
	for t_f in "$R"/gamescope*; do
		[ -e "$t_f" ] && t_names="$t_names${t_f##*/} "
	done
	[ "$t_names" = "gamescope-0 gamescope-environment " ] || t_fail "gamescope names in XDG_RUNTIME_DIR changed: $t_names"
	t_there "$R/bathysphere/hostd.sock"
	t_hostd_data
	t_run "$REL1/bathys-verify-clean"
	t_rc 1 "verify-clean while installed"
	t_out "Something is left."
	t_run "$REL1/bathys-verify-clean" --json
	t_rc 1 "verify-clean --json while installed"
	jq -e '.clean == false and (.left | length) > 0' "$W/out" >/dev/null || t_fail "verify-clean --json while installed: $(head -c 300 "$W/out")"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_out "Nothing left."
	t_out "Bathysphere is removed."
	[ "$(t_count bathys-hostd)" = 0 ] || t_fail "hostd still runs after uninstall"
	t_snap after
	t_same before after "install + uninstall"
	t_run "$REL1/bathys-verify-clean"
	t_rc 0 "verify-clean after uninstall"
	t_out "Nothing left."
	t_run "$REL1/bathys-verify-clean" --json
	t_rc 0 "verify-clean --json"
	jq -e '.schema == "bathys-verify-clean/1" and .clean == true and (.left | length) == 0 and (.kept | index("~/bathysphere-reports"))' \
		"$W/out" >/dev/null || t_fail "verify-clean --json: $(head -c 400 "$W/out")"
	grep -q 'cat bathysphere-hostd.service' "$S/calls" || t_fail "verify-clean did not ask systemd"
}

# Nothing in the home folder at all: install makes and records every parent folder.
c_bare_home() {
	t_new_world
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install into an empty home"
	t_out "shortcut was not added"
	t_there "$H/.local/share/bathysphere"
	t_manifest_ok
	MF has "$T_MANIFEST" "$H/.local/state" || t_fail "HOME/.local/state is not recorded"
	MF has "$T_MANIFEST" "$H/.local/share" || t_fail "HOME/.local/share (hostd's parent) is not recorded"
	MF has "$T_MANIFEST" "$H/.cache" || t_fail "HOME/.cache is not recorded"
	t_gone "$H/.bathysphere-install.tmp"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "bare home"
}

c_reinstall() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "first install"
	t_snap first
	cp "$T_MANIFEST" "$W/manifest.first"
	t_run "$REL1/install.sh"
	t_rc 0 "second install"
	t_snap second
	t_same first second "reinstall"
	cmp -s "$W/manifest.first" "$T_MANIFEST" || t_fail "the manifest changed on reinstall"
	t_manifest_ok
	grep -q '^--user stop bathysphere-hostd.service' "$S/calls" || t_fail "reinstall did not stop the service first"
	[ "$(t_count bathys-hostd)" = 1 ] || t_fail "hostd does not run after reinstall"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "reinstall + uninstall"
}

c_upgrade() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install 0.1.0"
	t_hostd_data
	t_run "$REL2/install.sh"
	t_rc 0 "upgrade to 0.2.0"
	t_out "Bathysphere 0.2.0 is installed"
	t_gone "$T_PREFIX/share/bathysphere/web/assets/app 1.js"
	t_gone "$T_PREFIX/share/bathysphere/web/old/gone.css"
	t_gone "$T_PREFIX/share/bathysphere/web/old"
	t_there "$T_PREFIX/share/bathysphere/web/assets/app 2.js"
	grep -q 'l3 v2' "$T_PREFIX/share/bathysphere/shim/shim-l3.js" || t_fail "shim-l3.js was not replaced"
	# A new Python version replaces the old one, its empty folder too.
	t_gone "$T_PREFIX/share/bathysphere/python/lib/python3.14"
	t_gone "$T_PREFIX/share/bathysphere/python/bin/python3.14"
	t_mode "$T_PREFIX/share/bathysphere/python/bin/python3.15" 755
	grep -q 0.2.0 "$T_PREFIX/share/bathysphere/installer/VERSION" || t_fail "the installed uninstall copy is old"
	for p in "$T_PREFIX/share/bathysphere/web/assets/app 1.js" "$T_PREFIX/share/bathysphere/web/old" "$T_PREFIX/share/bathysphere/web/old/gone.css"; do
		if MF has "$T_MANIFEST" "$p"; then
			t_fail "the manifest still records $p"
		fi
	done
	MF has "$T_MANIFEST" "$H/.local/share/Steam/.cef-enable-remote-debugging" || t_fail "the upgrade lost hostd's entry"
	t_there "$T_DATA/plugins/io.example.one/1.0.0/manifest.json"
	t_there "$T_STATE/state.json"
	t_manifest_ok
	[ "$(t_count bathys-hostd)" = 1 ] || t_fail "hostd does not run after the upgrade"
	t_run "$REL2/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "upgrade + uninstall"
}

c_foreign() {
	t_new_world
	t_populate
	mkdir -p "$H/.local/lib/bathysphere/bin"
	printf 'mine\n' >"$H/.local/lib/bathysphere/bin/bathys"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 1 "install over a foreign file"
	t_out "this installer did not make them"
	t_out "$TL/.local/lib/bathysphere/bin/bathys"
	t_snap after
	t_same before after "refused install"

	t_new_world
	t_populate
	mkdir -p "$H/.config/systemd/user"
	printf '[Service]\nExecStart=/bin/true\n' >"$H/.config/systemd/user/bathysphere-hostd.service"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 1 "install over a foreign unit"
	t_out "$TL/.config/systemd/user/bathysphere-hostd.service"
	t_snap after
	t_same before after "refused install (unit)"

	t_new_world
	t_populate
	mkdir -p "$H/.local/lib/bathysphere"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 1 "install into a foreign prefix folder"
	t_snap after
	t_same before after "refused install (prefix)"

	t_new_world
	t_populate
	mkdir -p "$H/.config/systemd/user/graphical-session.target.wants"
	ln -s /dev/null "$H/.config/systemd/user/graphical-session.target.wants/bathysphere-hostd.service"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 1 "install over a foreign enable link"
	t_snap after
	t_same before after "refused install (link)"
}

c_root() {
	t_new_world
	t_populate
	t_snap before
	W_ROOT=1
	t_run "$REL1/install.sh"
	t_rc 1 "install as root"
	t_out "Do not run this as root"
	t_run "$REL1/uninstall.sh"
	t_rc 1 "uninstall as root"
	t_out "Do not run this as root"
	t_run "$REL1/bathys-verify-clean"
	t_rc 3 "verify-clean as root (nothing was checked)"
	t_run "$REL1/bathys-verify-clean" --json
	t_rc 3 "verify-clean --json as root"
	# The reason goes to stderr too ($W/out has both); the JSON document starts at "{".
	sed -n '/^{/,$p' "$W/out" | jq -e '.checked == false and .clean == false and (.error | test("root"))' >/dev/null 2>&1 ||
		t_fail "verify-clean --json as root: $(head -c 300 "$W/out")"
	W_ROOT=
	W_HOME="<unset>"
	t_run "$REL1/bathys-verify-clean" --json
	t_rc 3 "verify-clean --json without HOME"
	W_HOME=$H
	t_run "$REL1/bathys-verify-clean" --json
	jq -e '.checked == true' "$W/out" >/dev/null 2>&1 || t_fail "verify-clean --json lacks \"checked\": true: $(head -c 300 "$W/out")"
	t_snap after
	t_same before after "root refused"
}

c_bad_payload() {
	t_new_world
	t_populate
	t_snap before
	B="$W/rel/bathysphere-0.1.0-x86_64"
	t_copy_release "$REL1" "$B"
	printf 'x' >>"$B/share/bathysphere/web/index.html"
	t_run "$B/install.sh"
	t_rc 1 "a changed file"
	t_out "do not match their checksums"
	t_copy_release "$REL1" "$B"
	printf 'extra\n' >"$B/share/bathysphere/extra.js"
	t_run "$B/install.sh"
	t_rc 1 "an extra file"
	t_copy_release "$REL1" "$B"
	ln -s /etc/passwd "$B/share/bathysphere/link"
	t_run "$B/install.sh"
	t_rc 1 "a symbolic link"
	t_copy_release "$REL1" "$B"
	rm "$B/share/bathysphere/media.wasm"
	t_run "$B/install.sh"
	t_rc 1 "a missing file"
	t_copy_release "$REL1" "$B"
	rm "$B/PAYLOAD.sha256"
	t_run "$B/install.sh"
	t_rc 1 "no PAYLOAD.sha256"
	t_copy_release "$REL1" "$B"
	sed 's/  / /' "$B/PAYLOAD.sha256" >"$W/p" && cp "$W/p" "$B/PAYLOAD.sha256"
	t_run "$B/install.sh"
	t_rc 1 "PAYLOAD.sha256 in a bad format"
	t_copy_release "$REL1" "$B"
	rm "$B/bin/bathys-sandbox"
	t_payload "$B"
	t_run "$B/install.sh"
	t_rc 1 "a consistent payload without bin/bathys-sandbox"
	t_out "has no bin/bathys-sandbox"
	t_snap after
	t_same before after "bad payloads write nothing"
}

# Kill the installer (SIGKILL) at each of its steps in turn. After each, uninstall must leave
# the tree exactly as before; on every other step, install is run again first.
c_kill_install() {
	t_new_world
	t_populate
	t_snap before
	t_k=1
	while [ "$t_k" -lt 400 ]; do
		W_KILL=$t_k
		t_run "$REL1/install.sh"
		W_KILL=
		if [ "$RC" = 0 ]; then
			break
		fi
		if [ "$RC" != 137 ]; then
			t_fail "install killed at step $t_k: exit $RC"
			t_show
			break
		fi
		if [ $((t_k % 2)) = 0 ]; then
			t_run "$REL1/install.sh"
			t_rc 0 "install after a kill at step $t_k"
		fi
		t_run "$REL1/uninstall.sh"
		t_rc 0 "uninstall after a kill at step $t_k"
		t_snap "k$t_k"
		t_same before "k$t_k" "install killed at step $t_k"
		[ "$(t_count bathys-hostd)" = 0 ] || t_fail "hostd runs after uninstall (kill at step $t_k)"
		t_k=$((t_k + 1))
	done
	[ "$t_k" -gt 20 ] || t_fail "only $t_k install steps"
	t_say "      (install has $((t_k - 1)) steps)"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "final uninstall"
	t_snap final
	t_same before final "after the kill loop"
}

c_kill_upgrade() {
	t_new_world
	t_populate
	t_snap before
	t_k=1
	while [ "$t_k" -lt 400 ]; do
		t_run "$REL1/install.sh"
		t_rc 0 "install 0.1.0"
		t_hostd_data
		W_KILL=$t_k
		t_run "$REL2/install.sh"
		W_KILL=
		t_done=0
		if [ "$RC" = 0 ]; then
			t_done=1
		elif [ "$RC" != 137 ]; then
			t_fail "upgrade killed at step $t_k: exit $RC"
			t_show
			break
		fi
		t_run "$REL1/uninstall.sh"
		t_rc 0 "uninstall after an upgrade killed at step $t_k"
		t_snap "k$t_k"
		t_same before "k$t_k" "upgrade killed at step $t_k"
		[ "$t_done" = 0 ] || break
		t_k=$((t_k + 1))
	done
	t_say "      (the upgrade has $((t_k - 1)) steps)"
}

c_kill_uninstall() {
	t_new_world
	t_populate
	t_snap before
	t_k=1
	while [ "$t_k" -lt 400 ]; do
		t_run "$REL1/install.sh"
		t_rc 0 "install"
		t_hostd_data
		W_KILL=$t_k
		t_run "$REL1/uninstall.sh"
		W_KILL=
		t_done=0
		if [ "$RC" = 0 ]; then
			t_done=1
		elif [ "$RC" != 137 ]; then
			t_fail "uninstall killed at step $t_k: exit $RC"
			t_show
			break
		else
			t_run "$REL1/uninstall.sh"
			t_rc 0 "uninstall again after a kill at step $t_k"
		fi
		t_snap "k$t_k"
		t_same before "k$t_k" "uninstall killed at step $t_k"
		[ "$t_done" = 0 ] || break
		t_k=$((t_k + 1))
	done
	t_say "      (uninstall has $((t_k - 1)) steps)"
}

# Paths that hostd might record, with every kind of awkward name.
t_weird_files() {
	python3 - "$H/made by hostd" "$T_MANIFEST" "$HERE/helpers/mf.py" <<'EOF'
import os, subprocess, sys
base, manifest, mf = sys.argv[1], sys.argv[2], sys.argv[3]
names = ["plain", "with space", 'quote"q', "single'q", "back\\slash", "new\nline", "tab\tname",
         "-rf", "--", "*", "?", "[a-z]", "$(touch PWNED)", "`touch PWNED2`", "café 日本 \U0001F600",
         "ctl\x01\x7f", "c1\u009b", "%s%n", ".hidden", "..x", "trailing space ", " sep"]
for n in names:
    p = os.path.join(base, n)
    subprocess.run([sys.executable, mf, "hostd-add", manifest, p], check=True)
    with open(p, "w") as f:
        f.write("hostd\n")
EOF
}

c_manifest_forms() {
	for t_form in array-compact array-pretty object object-first lines lines-crlf shuffled; do
		t_new_world
		t_populate
		t_paths
		mkdir "$H/made by hostd"
		printf 'decoy\n' >"$H/made by hostd/decoy"
		t_snap before
		t_run "$REL1/install.sh"
		t_rc 0 "install ($t_form)"
		t_hostd_data
		t_weird_files
		MF convert "$T_MANIFEST" "$t_form" || t_fail "cannot convert the manifest to $t_form"
		t_run "$REL1/uninstall.sh"
		t_rc 0 "uninstall with a manifest in form $t_form"
		t_snap after
		t_same before after "manifest form $t_form"
		t_gone "$C/PWNED"
		t_gone "$C/PWNED2"
	done
	# A single entry written as one pretty object is the line form too.
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "install"
	t_run "$REL1/uninstall.sh"
	mkdir -p "$T_STATE"
	printf 'x\n' >"$H/lonely"
	MF set "$T_MANIFEST" "{
  \"path\": \"$H/lonely\"
}
"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with a single pretty object"
	t_snap after
	t_same before after "single object manifest"
}

c_corrupt() {
	t_new_world
	t_populate
	t_paths
	t_snap base
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	cp "$T_MANIFEST" "$W/good"
	t_i=0
	for t_bad in '[{"path": "' 'not json' '[{"path": "/x\ud800"}]' '[{"path": "a", "path": "b"}]' '["string"]' \
		'[{"shortcut": "5"}]' '{"entries": 5}' '[{"path": "a"}] trailing' '42' '[{"path": "\u0000"}]'; do
		t_i=$((t_i + 1))
		MF set "$T_MANIFEST" "$t_bad"
		t_snap "c$t_i"
		t_run "$REL1/uninstall.sh"
		t_rc 1 "uninstall with corrupt manifest $t_i"
		t_out "cannot be read exactly"
		t_out "Nothing was changed"
		t_snap "c${t_i}after"
		t_same "c$t_i" "c${t_i}after" "corrupt manifest $t_i"
		[ "$(t_count bathys-hostd)" = 1 ] || t_fail "hostd was stopped (corrupt manifest $t_i)"
		t_run "$REL1/install.sh"
		t_rc 1 "install with corrupt manifest $t_i"
		t_out "send that file along"
		t_no_out "Move that file away"
	done
	printf '[{"path": "%s/x"}, {"path": "\377"}]' "$H" >"$T_MANIFEST"
	t_run "$REL1/uninstall.sh"
	t_rc 1 "uninstall with invalid UTF-8"
	printf '[{"path": "%s/x\000y"}]' "$H" >"$T_MANIFEST"
	t_run "$REL1/uninstall.sh"
	t_rc 1 "uninstall with a NUL byte"
	t_out "NUL"
	cp "$W/good" "$W/elsewhere.json"
	rm -f "$T_MANIFEST"
	ln -s "$W/elsewhere.json" "$T_MANIFEST"
	t_snap link
	t_run "$REL1/uninstall.sh"
	t_rc 1 "uninstall with a symlinked manifest"
	t_snap linkafter
	t_same link linkafter "symlinked manifest"
	rm -f "$T_MANIFEST"
	cp "$W/good" "$T_MANIFEST"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with the manifest restored"
	t_snap final
	t_same base final "corrupt manifests"
}

c_hostile() {
	t_new_world
	t_populate
	t_paths
	# Links that lead to gamescope's files in the runtime folder.
	ln -s "$R" "$H/runlink"
	ln -s . "$R/self"
	ln -s "$O/dir" "$H/linkdir"
	mkdir "$H/elsewhere" "$H/ne"
	printf 'keep\n' >"$H/elsewhere/f"
	ln -s "$H/elsewhere" "$H/rdir"
	printf 'user\n' >"$H/ne/user.txt"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	for t_e in "{\"path\": \"$O/victim\"}" '{"path": "relative/victim"}' "{\"path\": \"$H/../outside/victim\"}" \
		"{\"path\": \"$H/./Documents/notes.txt\"}" "{\"path\": \"$H//Documents/notes.txt\"}" "{\"path\": \"$H/Documents/\"}" \
		"{\"path\": \"$H/linkdir/f\"}" "{\"dir\": \"$H/rdir\"}" "{\"file\": \"$H/rdir/f\"}" "{\"dir\": \"$H/ne\"}" \
		"{\"path\": \"$H/bathysphere-reports/bathys-report-v0.tar.gz\"}" "{\"dir\": \"$H/bathysphere-reports\"}" \
		"{\"dir\": \"$H\"}" "{\"path\": \"$R/gamescope-0\"}" "{\"path\": \"$R/gamescope-environment\"}" \
		"{\"path\": \"$R/bathys-extra\"}" "{\"file\": \"$H/Documents\"}" "{\"path\": \"/etc/passwd\"}" \
		"{\"path\": \"$H/runlink/gamescope-0\"}" "{\"path\": \"$H/runlink/gamescope-environment\"}" \
		"{\"path\": \"$R/self/gamescope-environment\"}" "{\"path\": \"$O/.cef-enable-remote-debugging\"}" \
		"{\"file\": \"$H/Documents/shortcuts.vdf\"}" '{"frobnicate": "/home"}'; do
		MF add-raw "$T_MANIFEST" "$t_e" || t_fail "cannot add $t_e"
	done
	printf 'hostd\n' >"$R/bathys-extra"
	: >"$O/.cef-enable-remote-debugging"
	printf 'mine\n' >"$H/Documents/shortcuts.vdf"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with hostile entries"
	t_out "not safe to touch"
	t_out "it is outside your home folder"
	t_out "it has . or .. in it"
	t_out "leads outside your home folder through a symbolic link"
	t_out "replaced by a symbolic link"
	t_out "never removed"
	t_out "gamescope's files"
	t_out "does not know"
	t_out "recorded as a file but is a folder"
	t_out "no rule to remove it"
	t_there "$O/.cef-enable-remote-debugging"
	t_there "$H/Documents/shortcuts.vdf"
	rm -f "$O/.cef-enable-remote-debugging" "$H/Documents/shortcuts.vdf"
	t_snap after
	t_same before after "hostile manifest entries"
}

c_keep_data() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_hostd_data
	t_run "$REL1/uninstall.sh" --keep-data
	t_rc 0 "uninstall --keep-data"
	t_out "Kept:"
	t_there "$T_DATA/plugins/io.example.one/1.0.0/manifest.json"
	t_there "$T_STATE/state.json"
	t_there "$T_MANIFEST"
	t_there "$T_CACHE/media/io.example.one/a.png"
	t_gone "$T_PREFIX"
	t_gone "$T_UNIT"
	t_gone "$T_LINK"
	t_gone "$R/bathysphere"
	t_gone "$H/.local/share/Steam/.cef-enable-remote-debugging"
	t_run "$REL1/bathys-verify-clean"
	t_rc 0 "verify-clean after --keep-data"
	t_out "Nothing left."
	t_out "your plugins and their data (kept)"
	t_run "$REL1/bathys-verify-clean" --strict
	t_rc 1 "verify-clean --strict after --keep-data"
	t_run "$REL1/bathys-verify-clean" --json
	jq -e '.clean == true and (.kept | length) >= 3' "$W/out" >/dev/null || t_fail "verify-clean --json after --keep-data: $(head -c 300 "$W/out")"
	t_run "$REL1/install.sh"
	t_rc 0 "install over kept data"
	t_manifest_ok
	t_there "$T_DATA/plugins/io.example.one/1.0.0/manifest.json"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "full uninstall"
	t_snap after
	t_same before after "keep-data, reinstall, uninstall"
}

c_dry_run() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_hostd_data
	t_snap installed
	cp "$S/pid" "$W/pid.before"
	t_run "$REL1/uninstall.sh" --dry-run
	t_rc 0 "uninstall --dry-run"
	t_out "Dry run: nothing is changed."
	t_out "Would remove these files:"
	t_out "$TL/.local/lib/bathysphere/bin/bathys"
	t_out "Would remove the \"Bathysphere\" shortcut"
	t_snap dry
	t_same installed dry "--dry-run"
	cmp -s "$S/pid" "$W/pid.before" || t_fail "--dry-run touched the service"
	[ "$(t_count bathys-hostd)" = 1 ] || t_fail "--dry-run stopped hostd"
	if grep -q -e 'stop' -e 'disable' "$S/calls"; then
		t_fail "--dry-run called systemctl stop or disable"
	fi
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "dry run, then uninstall"
}

c_steam_running() {
	t_new_world
	t_populate
	t_paths
	cp "$(t_vdf)" "$W/vdf.before"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	cp "$(t_vdf)" "$W/vdf.installed"
	t_hostd_data
	t_start_steam
	t_run "$REL1/uninstall.sh"
	t_rc 2 "uninstall while Steam runs"
	t_out "Steam is running"
	t_out "Remove non-Steam game from your library"
	t_gone "$T_PREFIX"
	t_gone "$T_UNIT"
	t_gone "$T_DATA"
	t_gone "$T_STATE"
	t_gone "$R/bathysphere"
	cmp -s "$(t_vdf)" "$W/vdf.installed" || t_fail "shortcuts.vdf changed while Steam ran"
	t_run "$REL1/bathys-verify-clean"
	t_rc 1 "verify-clean with the shortcut left"
	t_out "a Bathysphere shortcut is still in this Steam shortcuts file"
	t_run "$REL1/bathys-verify-clean" --json
	jq -e '.clean == false and ([.results[] | select(.id == "shortcut" and .status == "fail")] | length) == 1' "$W/out" >/dev/null ||
		t_fail "verify-clean --json does not report the shortcut: $(head -c 300 "$W/out")"
	t_stop_steam
	cp "$W/vdf.before" "$(t_vdf)"
	t_snap after
	t_same before after "everything but the shortcut"
}

c_steam_at_install() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_start_steam
	t_run "$REL1/install.sh"
	t_rc 0 "install while Steam runs"
	t_out "Steam is running, so the \"Bathysphere\" shortcut was not added."
	t_out "$TL/.local/lib/bathysphere/bin/bathys home add"
	if tr '\000' '\n' <"$(t_vdf)" | grep -q -e '--bathys-shortcut=home'; then
		t_fail "the shortcut was added while Steam ran"
	fi
	if jq -e 'map(select(.shortcut)) | length > 0' "$T_MANIFEST" >/dev/null; then
		t_fail "a shortcut is recorded"
	fi
	t_stop_steam
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "install while Steam runs"
}

c_systemd_down() {
	t_new_world
	t_populate
	t_paths
	: >"$S/down"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install without systemd"
	t_out "systemd did not answer"
	t_out "systemctl --user enable --now bathysphere-hostd.service"
	t_there "$T_UNIT"
	t_gone "$T_LINK"
	[ "$(t_count bathys-hostd)" = 0 ] || t_fail "hostd runs although systemd is down"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall without systemd"
	t_out "did not answer"
	t_snap after
	t_same before after "no systemd"
}

c_manager_env() {
	t_new_world
	t_populate
	t_snap before
	printf 'XDG_STATE_HOME=%s\n' "$H/other state" >"$S/env"
	t_run "$REL1/install.sh"
	t_rc 1 "systemd with another XDG_STATE_HOME"
	t_out "do not agree on XDG_STATE_HOME"
	printf 'HOME=/somewhere/else\n' >"$S/env"
	t_run "$REL1/install.sh"
	t_rc 1 "systemd with another HOME"
	printf 'BATHYS_PREFIX=/opt/bathys\n' >"$S/env"
	t_run "$REL1/install.sh"
	t_rc 1 "systemd with BATHYS_PREFIX"
	printf 'BATHYS_HOME=%s\n' "$W/test home" >"$S/env"
	t_run "$REL1/install.sh"
	t_rc 1 "systemd with BATHYS_HOME"
	t_out "systemd sets BATHYS_HOME"
	printf 'XDG_RUNTIME_DIR=%s\n' "$W/other run" >"$S/env"
	t_run "$REL1/install.sh"
	t_rc 1 "systemd with another XDG_RUNTIME_DIR"
	t_out "but systemd uses"
	printf 'XDG_STATE_HOME=%s\n' "$H/.local/state" >"$S/env"
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "systemd with the same XDG_STATE_HOME, written out"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	printf 'XDG_DATA_HOME=%s\n' "$H/elsewhere" >"$S/env"
	t_run "$REL1/uninstall.sh"
	t_rc 1 "uninstall with another XDG_DATA_HOME in systemd"
	rm -f "$S/env"
	t_snap after
	t_same before after "manager environment checks"
}

c_home_checks() {
	t_new_world
	t_populate
	printf 'file\n' >"$W/afile"
	t_snap before
	for t_h in "<unset>" "" "relative/home" "/" "$W/missing" "$W/afile"; do
		W_HOME=$t_h
		t_run "$REL1/install.sh"
		t_rc 1 "install with HOME=$t_h"
	done
	if [ -d "$T/notmine" ]; then
		W_HOME="$T/notmine"
		t_run "$REL1/install.sh"
		t_rc 1 "install with a HOME owned by someone else"
		t_out "does not belong to you"
	fi
	W_HOME=$H
	W_BPREFIX=/opt/bathysphere
	t_run "$REL1/install.sh"
	t_rc 1 "install with BATHYS_PREFIX"
	t_out "BATHYS_PREFIX"
	W_BPREFIX=
	W_BHOME="$W/bh"
	t_run "$REL1/install.sh"
	t_rc 1 "install with BATHYS_HOME"
	W_BHOME=
	W_XDG_STATE="$O/state"
	t_run "$REL1/install.sh"
	t_rc 1 "install with XDG_STATE_HOME outside HOME"
	t_out "outside your home folder"
	W_XDG_STATE="$H/./state"
	t_run "$REL1/install.sh"
	t_rc 1 "install with XDG_STATE_HOME not plain"
	W_XDG_STATE=
	mkdir -p "$H/bathysphere/src"
	printf 'my code\n' >"$H/bathysphere/src/main.rs"
	ln -s "$H/bathysphere-reports" "$H/rlink"
	t_snap xdgbefore
	for t_v in XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME XDG_CONFIG_HOME; do
		for t_d in "$H" "$H/" "$H/bathysphere-reports" "$H/rlink/x" "$H/.local/lib/bathysphere/share" "$H/.local/lib"; do
			W_XDG_DATA='' W_XDG_STATE='' W_XDG_CACHE='' W_XDG_CONFIG=''
			case $t_v:$t_d in XDG_CONFIG_HOME:"$H/.local/lib") continue ;; esac
			case $t_v in
			XDG_DATA_HOME) W_XDG_DATA=$t_d ;;
			XDG_STATE_HOME) W_XDG_STATE=$t_d ;;
			XDG_CACHE_HOME) W_XDG_CACHE=$t_d ;;
			*) W_XDG_CONFIG=$t_d ;;
			esac
			t_run "$REL1/install.sh"
			t_rc 1 "install with $t_v=$t_d"
			t_run "$REL1/uninstall.sh"
			t_rc 1 "uninstall with $t_v=$t_d"
		done
	done
	W_XDG_DATA='' W_XDG_STATE='' W_XDG_CACHE='' W_XDG_CONFIG=''
	t_snap xdgafter
	t_same xdgbefore xdgafter "XDG folders in the wrong places"
	rm -rf "$H/bathysphere" "$H/rlink"
	ln -s "$O" "$H/.config/systemd"
	t_run "$REL1/install.sh"
	t_rc 1 "install with ~/.config/systemd leading outside"
	t_out "leads outside your home folder"
	rm "$H/.config/systemd"
	W_XDG_STATE="relative/state"
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "a relative XDG_STATE_HOME is ignored"
	W_XDG_STATE=
	t_paths
	t_there "$H/.local/state/bathysphere/install-manifest.json"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "HOME checks"
}

c_platform() {
	t_new_world
	t_populate
	t_snap before
	mkdir -p "$W/bin"
	# shellcheck disable=SC2016 # the $1 is for the fake uname
	printf '#!/bin/sh\ncase $1 in -m) echo aarch64 ;; *) echo Linux ;; esac\n' >"$W/bin/uname"
	chmod 755 "$W/bin/uname"
	W_PATH="$W/bin:$T_FAKEPATH"
	t_run "$REL1/install.sh"
	t_rc 1 "install on aarch64"
	t_out "x86_64"
	# shellcheck disable=SC2016 # the $1 is for the fake uname
	printf '#!/bin/sh\ncase $1 in -m) echo x86_64 ;; *) echo FreeBSD ;; esac\n' >"$W/bin/uname"
	t_run "$REL1/install.sh"
	t_rc 1 "install on FreeBSD"
	t_out "runs on Linux"
	t_snap after
	t_same before after "platform checks"
}

c_xdg_custom() {
	t_new_world
	t_populate
	W_XDG_STATE="$H/my state"
	W_XDG_CONFIG="$H/my config"
	W_XDG_DATA="$H/data dir/deep"
	W_XDG_CACHE="$H/cache dir"
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install with custom XDG folders"
	t_check_unit "$T_UNIT"
	[ -L "$T_LINK" ] || t_fail "not enabled in the custom config folder"
	t_there "$T_MANIFEST"
	t_there "$T_DATA/plugins"
	t_manifest_ok
	t_hostd_data
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with custom XDG folders"
	t_snap after
	t_same before after "custom XDG folders"
}

c_usage() {
	t_new_world
	t_populate
	t_snap before
	t_run "$REL1/install.sh" --bogus
	t_rc 2 "install --bogus"
	t_out "Usage: bash install.sh"
	t_run "$REL1/install.sh" --help
	t_rc 0 "install --help"
	t_run "$REL1/uninstall.sh" --bogus
	t_rc 3 "uninstall --bogus"
	t_run "$REL1/uninstall.sh" --help
	t_rc 0 "uninstall --help"
	t_out "--keep-data"
	t_run "$REL1/bathys-verify-clean" --bogus
	t_rc 2 "verify-clean --bogus"
	t_run "$REL1/bathys-verify-clean" --manifest
	t_rc 2 "verify-clean --manifest without a file"
	t_run "$REL1/bathys-verify-clean" --help
	t_rc 0 "verify-clean --help"
	t_snap after
	t_same before after "usage"
}

c_decky() {
	t_new_world
	t_populate
	t_paths
	mkdir -p "$H/homebrew/services"
	: >"$H/homebrew/services/PluginLoader"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_hostd_data
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with Decky"
	t_out "Kept Steam's debug flag"
	t_there "$H/.local/share/Steam/.cef-enable-remote-debugging"
	t_run "$REL1/bathys-verify-clean"
	t_rc 0 "verify-clean with Decky"
	t_out "Decky Loader uses it"
	rm -f "$H/.local/share/Steam/.cef-enable-remote-debugging"
	t_snap after
	t_same before after "Decky keeps the flag"
}

c_artwork() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_hostd_data
	mkdir -p "$T_DATA/plugin-data/io.example.one/artwork-backup"
	printf '{"version": 1, "entries": [{"account": 12345678, "appid": 10, "kind": "hero", "written": "aa", "backups": []}]}\n' \
		>"$T_DATA/plugin-data/io.example.one/artwork-backup/ledger.json"
	t_snap art
	t_run "$REL1/uninstall.sh"
	t_rc 1 "uninstall with changed artwork"
	t_out "changed artwork"
	t_snap art2
	t_same art art2 "refused because of artwork"
	t_run "$REL1/bathys-verify-clean"
	t_out "artwork"
	t_run "$REL1/uninstall.sh" --discard-artwork
	t_rc 0 "uninstall --discard-artwork"
	t_snap after
	t_same before after "artwork discarded"
}

# The download is gone: the copy in the prefix uninstalls, itself included.
c_installed_copy() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	B="$W/dl/bathysphere-0.1.0-x86_64"
	t_copy_release "$REL1" "$B"
	t_run "$B/install.sh"
	t_rc 0 "install"
	t_hostd_data
	rm -rf "$W/dl"
	t_run "$T_UNINST"
	t_rc 0 "uninstall with the installed copy"
	t_out "Nothing left."
	t_snap after
	t_same before after "the installed uninstall.sh"
}

c_flags() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh" --no-start --no-home
	t_rc 0 "install --no-start --no-home"
	t_out "It starts at your next login."
	t_out "(--no-home)"
	[ "$(t_count bathys-hostd)" = 0 ] || t_fail "hostd was started with --no-start"
	[ -L "$T_LINK" ] || t_fail "--no-start did not enable the service"
	if tr '\000' '\n' <"$(t_vdf)" | grep -q -e '--bathys-shortcut=home'; then
		t_fail "--no-home added the shortcut"
	fi
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "--no-start --no-home"
}

c_warnings() {
	t_new_world
	t_populate
	printf 'capability,yama\n' >"$SR/sys/kernel/security/lsm"
	printf '0\n' >"$SR/proc/sys/kernel/unprivileged_userns_clone"
	printf '1\n' >"$SR/proc/sys/kernel/apparmor_restrict_unprivileged_userns"
	t_snap before
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "install with sandbox warnings"
	t_out "Warnings:"
	t_out "Landlock is not turned on"
	t_out "kernel.unprivileged_userns_clone = 0"
	t_out "AppArmor limits"
	t_out "bathys doctor"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "warnings"
}

c_accounts() {
	t_new_world
	t_populate
	mkdir -p "$H/.local/share/Steam/userdata/87654321/config"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install with two Steam accounts"
	t_out "several Steam accounts"
	t_out "home add"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "two accounts"
}

# A shortcuts backup that was there before is the user's: `bathys home add|remove` never write
# over it and nothing records it, so it stays unchanged. A backup an earlier version moved aside
# (<backup>.bathys-saved) and left there when a run stopped half way is put back by the next run.
c_backup_kept() {
	t_new_world
	t_populate
	t_paths
	t_bk="$(t_vdf).bathysphere-backup"
	printf 'USER BACKUP FROM LAST YEAR\n' >"$t_bk"
	cp "$t_bk" "$W/backup.before"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	cmp -s "$W/backup.before" "$t_bk" || t_fail "install changed the user's backup"
	t_gone "$t_bk.bathys-saved"
	tr '\000' '\n' <"$(t_vdf)" | grep -q -e '--bathys-shortcut=home' || t_fail "no Home shortcut in shortcuts.vdf"
	if MF has "$T_MANIFEST" "$t_bk"; then
		t_fail "the user's backup is recorded"
	fi
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_out "was there before Bathysphere was installed"
	cmp -s "$W/backup.before" "$t_bk" || t_fail "uninstall changed the user's backup"
	t_run "$REL1/bathys-verify-clean"
	t_rc 0 "verify-clean"
	t_out "Kept:"
	t_snap after
	t_same before after "the user's backup"
	# A run that stopped half way: the backup waits under the saved name, and a copy that
	# bathys made is in its place.
	t_run "$REL1/install.sh"
	t_rc 0 "install again"
	mv "$t_bk" "$t_bk.bathys-saved"
	printf 'copy made by bathys\n' >"$t_bk"
	t_run "$REL1/bathys-verify-clean"
	t_out "moved aside by a run that did not finish"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall after a run that stopped half way"
	cmp -s "$W/backup.before" "$t_bk" || t_fail "uninstall did not put the saved backup back"
	t_snap after2
	t_same before after2 "uninstall puts the saved backup back"
	mv "$t_bk" "$t_bk.bathys-saved"
	t_run "$REL1/install.sh"
	t_rc 0 "install after a run that stopped half way"
	cmp -s "$W/backup.before" "$t_bk" || t_fail "install did not put the saved backup back"
	t_gone "$t_bk.bathys-saved"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "final uninstall"
	t_snap after3
	t_same before after3 "install puts the saved backup back"
}

# ~/.config is a link to a folder inside the home (dotfiles managers do this): it works, and
# uninstall removes what it made through the link.
c_linked_config() {
	t_new_world
	t_populate
	rmdir "$H/.config"
	mkdir -p "$H/dotfiles/config"
	ln -s "$H/dotfiles/config" "$H/.config"
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install with a linked ~/.config"
	t_check_unit "$H/dotfiles/config/systemd/user/bathysphere-hostd.service"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with a linked ~/.config"
	t_snap after
	t_same before after "linked ~/.config"
}

# A recorded file and the unit that someone replaced with links to folders outside the home
# folder: reinstalling replaces the links and writes nothing through them.
c_symlink_targets() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh" --no-start --no-home
	t_rc 0 "install"
	mkdir -p "$O/binsink" "$O/unitsink"
	rm "$T_PREFIX/bin/bathys-overlay" "$T_UNIT"
	ln -s "$O/binsink" "$T_PREFIX/bin/bathys-overlay"
	ln -s "$O/unitsink" "$T_UNIT"
	t_run "$REL1/install.sh" --no-start --no-home
	t_rc 0 "reinstall over links to folders"
	if [ -L "$T_PREFIX/bin/bathys-overlay" ] || [ ! -f "$T_PREFIX/bin/bathys-overlay" ]; then
		t_fail "bin/bathys-overlay is not a file again"
	fi
	if [ -L "$T_UNIT" ] || [ ! -f "$T_UNIT" ]; then
		t_fail "the unit is not a file again"
	fi
	t_check_unit "$T_UNIT"
	for t_f in "$O/binsink"/* "$O/binsink"/.[!.]* "$O/unitsink"/* "$O/unitsink"/.[!.]*; do
		if [ -e "$t_f" ] || [ -L "$t_f" ]; then
			t_fail "install wrote through a link: $t_f"
		fi
	done
	rmdir "$O/binsink" "$O/unitsink"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "links at recorded files"
}

# Options that bash takes from the environment (SHELLOPTS, BASHOPTS, GLOBIGNORE) change
# nothing. (dash ignores them; the case runs there too.)
c_shell_options() {
	t_new_world
	t_populate
	rmdir "$H/.local/state"
	t_paths
	printf '#!/bin/sh\nSHELLOPTS=noglob:nounset:errexit:pipefail:noclobber\nBASHOPTS=failglob:nullglob:nocasematch:dotglob\nGLOBIGNORE="*"\nexport SHELLOPTS BASHOPTS GLOBIGNORE\nexec "%s" "$@"\n' "$T_SH" >"$W/optsh"
	chmod 755 "$W/optsh"
	t_sh_save=$T_SH
	T_SH="$W/optsh"
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install with shell options"
	t_out "Added the \"Bathysphere\" shortcut"
	t_hostd_data
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with shell options"
	t_snap after
	t_same before after "install and uninstall with shell options"
	# The repro: ~/.local/state was made by install.sh and other programs use it now; systemd
	# does not answer; a plugin saved artwork.
	T_SH=$t_sh_save
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "install"
	MF has "$T_MANIFEST" "$H/.local/state" || t_fail "install did not record ~/.local/state"
	mkdir -p "$H/.local/state/wireplumber"
	printf 'other program\n' >"$H/.local/state/wireplumber/default-nodes"
	mkdir -p "$T_DATA/plugin-data/io.example.one/artwork-backup"
	printf '{"version": 1, "entries": [{"appid": 1}]}\n' >"$T_DATA/plugin-data/io.example.one/artwork-backup/ledger.json"
	FAKE_SYSTEMD=$S "$T/fakebin/systemctl" --user stop bathysphere-hostd.service
	: >"$S/down"
	T_SH="$W/optsh"
	t_run "$REL1/uninstall.sh"
	t_rc 1 "uninstall with shell options and changed artwork"
	t_out "changed artwork"
	t_there "$T_DATA/plugin-data/io.example.one/artwork-backup/ledger.json"
	t_run "$REL1/uninstall.sh" --discard-artwork
	t_rc 0 "uninstall --discard-artwork with shell options"
	T_SH=$t_sh_save
	t_there "$H/.local/state/wireplumber/default-nodes"
	rm -rf "$H/.local/state"
	rm -f "$S/down"
	t_snap after2
	t_same before after2 "other programs' state is kept"
}

# XDG_RUNTIME_DIR must be the user's private runtime folder. The home folder, a folder in it,
# or a folder others can open is refused before anything changes, also when systemd does not
# answer (it would otherwise tell the right folder).
c_runtime_dir() {
	t_new_world
	t_populate
	t_paths
	mkdir -p "$H/bathysphere/src" "$O/work" "$H/run"
	chmod 700 "$H/run"
	printf 'my code\n' >"$H/bathysphere/src/main.rs"
	printf 'thesis\n' >"$O/work/thesis.odt"
	t_snap before
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "install"
	MF add-raw "$T_MANIFEST" "{\"path\": \"$O/work/thesis.odt\"}" || t_fail "cannot add an entry"
	: >"$S/down"
	t_snap installed
	for t_r in "$H" "$H/run" "$O/work" "$O"; do
		W_RUNTIME=$t_r
		t_run "$REL1/uninstall.sh"
		t_rc 1 "uninstall with XDG_RUNTIME_DIR=$t_r"
		t_out "is not your private runtime folder"
		t_run "$REL1/install.sh" --no-home
		t_rc 1 "install with XDG_RUNTIME_DIR=$t_r"
		t_run "$REL1/bathys-verify-clean"
		t_rc 3 "verify-clean with XDG_RUNTIME_DIR=$t_r"
	done
	W_RUNTIME=$R
	t_snap refused
	t_same installed refused "refused runtime folders"
	rm -f "$S/down"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_there "$O/work/thesis.odt"
	t_snap after
	t_same before after "runtime folder checks"
}

# `bathys home add` killed half way leaves a temporary file next to shortcuts.vdf: install says
# the shortcut was not added, verify-clean reports such files, uninstall removes them.
c_cli_interrupted() {
	t_new_world
	t_populate
	t_paths
	t_cfg="$H/.local/share/Steam/userdata/12345678/config"
	t_snap before
	: >"$S/bathys-die"
	t_run "$REL1/install.sh"
	rm -f "$S/bathys-die"
	t_rc 0 "install with bathys killed half way"
	t_out "shortcut was not added"
	t_out "stopped before it finished"
	t_n=0
	for t_f in "$t_cfg"/.shortcuts.vdf.bathys-tmp-*; do
		[ -f "$t_f" ] && t_n=$((t_n + 1))
	done
	[ "$t_n" -ge 1 ] || t_fail "bathys left no temporary file (the test is wrong)"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "interrupted bathys home add"
	: >"$t_cfg/.shortcuts.vdf.bathys-tmp-1-2-0"
	: >"$t_cfg/.shortcuts.vdf.bathysphere-backup.bathys-tmp-1-3-0"
	t_run "$REL1/bathys-verify-clean"
	t_rc 1 "verify-clean with temporary files"
	t_out ".shortcuts.vdf.bathys-tmp-1-2-0"
	t_out ".shortcuts.vdf.bathysphere-backup.bathys-tmp-1-3-0"
	rm -f "$t_cfg/.shortcuts.vdf.bathys-tmp-1-2-0" "$t_cfg/.shortcuts.vdf.bathysphere-backup.bathys-tmp-1-3-0"
}

# ~/bathysphere-reports is a link to another folder: what is in there is protected all the same.
c_reports_link() {
	t_new_world
	t_populate
	t_paths
	rm -rf "$H/bathysphere-reports"
	mkdir -p "$H/Documents/reports"
	printf 'report\n' >"$H/Documents/reports/r1.tar.gz"
	ln -s "$H/Documents/reports" "$H/bathysphere-reports"
	t_snap before
	W_XDG_CACHE="$H/Documents/reports"
	t_run "$REL1/install.sh"
	t_rc 1 "install with XDG_CACHE_HOME in the linked reports folder"
	W_XDG_CACHE=
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_hostd_data
	MF add-raw "$T_MANIFEST" "{\"path\": \"$H/Documents/reports/r1.tar.gz\"}" || t_fail "cannot add an entry"
	MF add-raw "$T_MANIFEST" "{\"path\": \"$H/bathysphere-reports/r1.tar.gz\"}" || t_fail "cannot add an entry"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_out "never removed"
	t_there "$H/Documents/reports/r1.tar.gz"
	t_snap after
	t_same before after "linked reports folder"
}

# An entry whose path holds a line break does not make install.sh drop other entries.
c_newline_entry() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "install"
	MF add-raw "$T_MANIFEST" "{\"file\": \"$T_PREFIX/gone/x\\n$T_UNIT\"}" || t_fail "cannot add an entry"
	t_run "$REL1/install.sh" --no-home
	t_rc 0 "reinstall"
	MF has "$T_MANIFEST" "$T_UNIT" || t_fail "the unit's entry was dropped"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "an entry with a line break"
}

# A Steam account without shortcuts.vdf: `bathys home add` creates it. It is recorded first, with
# a rule: uninstall removes it only while it holds no shortcuts.
c_novdf() {
	t_new_world
	t_cfg="$H/.local/share/Steam/userdata/12345678/config"
	mkdir -p "$t_cfg" "$H/.steam"
	ln -s "$H/.local/share/Steam" "$H/.steam/steam"
	printf 'x\n' >"$t_cfg/localconfig.vdf"
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_out "Added the \"Bathysphere\" shortcut"
	jq -e --arg p "$t_cfg/shortcuts.vdf" 'map(select(.file == $p and .removeIf == "empty-steam-shortcuts")) | length == 1' \
		"$T_MANIFEST" >/dev/null || t_fail "shortcuts.vdf is not recorded with its rule"
	# install.sh takes no lock on the manifest, so it writes it only while hostd is stopped: the
	# advance record of shortcuts.vdf is there when hostd starts.
	jq -e --arg p "$t_cfg/shortcuts.vdf" 'map(select(.file == $p)) | length == 1' "$S/manifest-at-start" >/dev/null ||
		t_fail "install.sh recorded shortcuts.vdf after hostd started"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_out "Nothing left."
	t_snap after
	t_same before after "an account without shortcuts.vdf"
	# The user adds a shortcut of their own: the file stays.
	t_run "$REL1/install.sh"
	t_rc 0 "install again"
	python3 -c 'import sys; p = sys.argv[1]; d = open(p, "rb").read()
open(p, "wb").write(d[:-2] + b"\x000\x00\x01AppName\x00My Game\x00\x08" + d[-2:])' "$t_cfg/shortcuts.vdf"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with a shortcut of the user's"
	t_out "it now holds your shortcuts"
	tr '\000' '\n' <"$t_cfg/shortcuts.vdf" | grep -q -x 'My Game' || t_fail "the user's shortcut is gone"
	rm -f "$t_cfg/shortcuts.vdf"
	t_snap after2
	t_same before after2 "a shortcuts.vdf with the user's shortcut"
	# An account folder without config/.
	rm -rf "$t_cfg"
	t_snap before3
	t_run "$REL1/install.sh"
	t_rc 0 "install for an account without config/"
	t_out "Added the \"Bathysphere\" shortcut"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after3
	t_same before3 after3 "an account without config/"
}

# Steam's folder is a link to another drive: the debug flag (as hostd records it: resolved, or
# through the link) and the shortcuts backup that Bathysphere makes there are removed too.
c_steam_elsewhere() {
	t_new_world
	t_populate
	t_paths
	mv "$H/.local/share/Steam" "$O/Steam"
	ln -s "$O/Steam" "$H/.local/share/Steam"
	t_snap before
	for t_fl in "$O/Steam/.cef-enable-remote-debugging" "$H/.local/share/Steam/.cef-enable-remote-debugging"; do
		t_run "$REL1/install.sh"
		t_rc 0 "install"
		t_manifest_ok
		MF hostd-add "$T_MANIFEST" "$t_fl" || t_fail "cannot record the flag"
		: >"$t_fl"
		t_run "$REL1/uninstall.sh"
		t_rc 0 "uninstall with Steam on another drive (flag $t_fl)"
		t_out "Nothing left."
		t_no_out "not safe to touch"
		t_snap after
		t_same before after "Steam on another drive (flag $t_fl)"
	done
}

# A path that is a file in one release and a folder in the next (and back).
c_type_change() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	RA="$W/rel/a/bathysphere-0.1.0-x86_64"
	RB="$W/rel/b/bathysphere-0.2.0-x86_64"
	t_copy_release "$REL1" "$RA"
	printf 'one file\n' >"$RA/share/bathysphere/media-groups.d"
	t_payload "$RA"
	t_copy_release "$REL2" "$RB"
	mkdir "$RB/share/bathysphere/media-groups.d"
	printf '{}\n' >"$RB/share/bathysphere/media-groups.d/a.json"
	t_payload "$RB"
	t_run "$RA/install.sh"
	t_rc 0 "install A (a file)"
	t_run "$RB/install.sh"
	t_rc 0 "upgrade to B (the file becomes a folder)"
	t_there "$T_PREFIX/share/bathysphere/media-groups.d/a.json"
	t_manifest_ok
	t_run "$RA/install.sh"
	t_rc 0 "downgrade to A (the folder becomes a file)"
	[ -f "$T_PREFIX/share/bathysphere/media-groups.d" ] || t_fail "media-groups.d is not a file again"
	t_manifest_ok
	t_run "$RA/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "file and folder swap places"
	# A folder of the old release that holds a file nobody recorded stays, and install stops.
	t_run "$RB/install.sh"
	t_rc 0 "install B"
	printf 'mine\n' >"$T_PREFIX/share/bathysphere/media-groups.d/mine.json"
	t_run "$RA/install.sh"
	t_rc 1 "downgrade over a folder with an unrecorded file"
	t_out "this installer did not make them"
	t_there "$T_PREFIX/share/bathysphere/media-groups.d/mine.json"
	rm -f "$T_PREFIX/share/bathysphere/media-groups.d/mine.json"
	t_run "$RB/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after2
	t_same before after2 "stopped downgrade"
}

# CDPATH from the user's shell, and the scripts started by a relative path.
c_cdpath() {
	t_new_world
	t_populate
	t_paths
	mkdir -p "$W/decoy/my downloads/bathysphere-0.1.0-x86_64"
	printf '#!/bin/sh\nCDPATH="%s"\nexport CDPATH\nexec "%s" "$@"\n' "$W/decoy" "$T_SH" >"$W/cdsh"
	chmod 755 "$W/cdsh"
	t_snap before
	t_c_save=$C
	t_sh_save=$T_SH
	C="$T/rel"
	T_SH="$W/cdsh"
	t_run "my downloads/bathysphere-0.1.0-x86_64/install.sh"
	t_rc 0 "install with CDPATH set"
	t_run "my downloads/bathysphere-0.1.0-x86_64/bathys-verify-clean"
	t_rc 1 "verify-clean with CDPATH set (while installed)"
	t_run "my downloads/bathysphere-0.1.0-x86_64/uninstall.sh"
	t_rc 0 "uninstall with CDPATH set"
	C=$t_c_save
	T_SH=$t_sh_save
	t_snap after
	t_same before after "CDPATH"
}

# verify-clean (kit check K2) reports each kind of leftover on its own.
c_verify_leftovers() {
	t_new_world
	t_populate
	t_paths
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_run "$REL1/bathys-verify-clean"
	t_rc 0 "verify-clean after uninstall"
	mkdir -p "$W/hostdbin"
	cp "$(command -v sleep)" "$W/hostdbin/bathys-hostd"
	for t_what in prefix unit runtime processes; do
		case $t_what in
		prefix)
			mkdir -p "$T_PREFIX"
			t_left="$TL/.local/lib/bathysphere"
			;;
		unit)
			mkdir -p "${T_UNIT%/*}"
			t_unit_text >"$T_UNIT"
			t_left="$TL/.config/systemd/user/bathysphere-hostd.service"
			;;
		runtime)
			mkdir -m 700 "$R/bathysphere"
			t_left="$R/bathysphere"
			;;
		processes)
			"$W/hostdbin/bathys-hostd" 60 &
			t_hpid=$!
			sleep 0.2
			t_left=
			;;
		esac
		t_run "$REL1/bathys-verify-clean" --json
		t_rc 1 "verify-clean with a leftover $t_what"
		if ! jq -e --arg id "$t_what" --arg p "$t_left" '.clean == false and ([.results[] | select(.status == "fail")] | length) == 1
			and ([.results[] | select(.status == "fail" and .id == $id)] | length) == 1 and .left == [$p]' "$W/out" >/dev/null; then
			t_fail "verify-clean --json does not report exactly the leftover $t_what: $(head -c 600 "$W/out")"
		fi
		t_run "$REL1/bathys-verify-clean"
		t_rc 1 "verify-clean (text) with a leftover $t_what"
		t_out "Something is left."
		case $t_what in
		prefix) rmdir "$T_PREFIX" "$H/.local/lib" ;;
		unit) rm -rf "$H/.config/systemd" ;;
		runtime) rmdir "$R/bathysphere" ;;
		processes)
			kill "$t_hpid"
			wait "$t_hpid" 2>/dev/null
			;;
		esac
		t_run "$REL1/bathys-verify-clean"
		t_rc 0 "verify-clean after removing the leftover $t_what"
	done
}

# hostd that takes a few seconds to exit after SIGTERM, and a systemd that does not wait for
# it: uninstall.sh waits until it is gone before it removes anything.
c_slow_hostd() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_hostd_data
	: >"$S/stop-nowait"
	echo 3 >"$S/term-delay"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with a slow hostd"
	t_out "Nothing left."
	[ "$(t_count bathys-hostd)" = 0 ] || t_fail "hostd still runs after uninstall"
	rm -f "$S/stop-nowait" "$S/term-delay"
	t_snap after
	t_same before after "slow hostd"
}

# The kill loops of kill_install and kill_uninstall in an empty home: install.sh makes the state
# folder's parents through the staging folder and uninstall.sh removes them through it.
c_kill_bare() {
	t_new_world
	t_snap before
	t_k=1
	while [ "$t_k" -lt 400 ]; do
		W_KILL=$t_k
		t_run "$REL1/install.sh"
		W_KILL=
		if [ "$RC" = 0 ]; then
			break
		fi
		if [ "$RC" != 137 ]; then
			t_fail "install killed at step $t_k: exit $RC"
			t_show
			break
		fi
		t_run "$REL1/uninstall.sh"
		t_rc 0 "uninstall after a kill at step $t_k"
		t_snap "i$t_k"
		t_same before "i$t_k" "bare home, install killed at step $t_k"
		t_k=$((t_k + 1))
	done
	t_say "      (install in an empty home has $((t_k - 1)) steps)"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_k=1
	while [ "$t_k" -lt 400 ]; do
		t_run "$REL1/install.sh"
		t_rc 0 "install"
		t_paths
		mkdir -p "$T_DATA/plugins/io.example.one/1.0.0" "$T_CACHE/media/io.example.one" "$T_STATE/steam"
		printf '{}\n' >"$T_DATA/plugins/io.example.one/1.0.0/manifest.json"
		chmod 555 "$T_DATA/plugins/io.example.one/1.0.0"
		W_KILL=$t_k
		t_run "$REL1/uninstall.sh"
		W_KILL=
		t_done=0
		if [ "$RC" = 0 ]; then
			t_done=1
		elif [ "$RC" != 137 ]; then
			t_fail "uninstall killed at step $t_k: exit $RC"
			t_show
			break
		else
			t_run "$REL1/uninstall.sh"
			t_rc 0 "uninstall again after a kill at step $t_k"
		fi
		t_snap "u$t_k"
		t_same before "u$t_k" "bare home, uninstall killed at step $t_k"
		[ "$t_done" = 0 ] || break
		t_k=$((t_k + 1))
	done
	t_say "      (uninstall in an empty home has $((t_k - 1)) steps)"
}

# The user's shortcuts backup when install.sh or uninstall.sh is killed around `bathys home`:
# after the next run it is back, unchanged. (The steps before the shortcut are covered by
# kill_install and kill_uninstall; these loops start near it.)
c_kill_backup() {
	t_new_world
	t_populate
	t_paths
	t_bk="$(t_vdf).bathysphere-backup"
	printf 'USER BACKUP\n' >"$t_bk"
	cp "$t_bk" "$W/backup.before"
	t_snap before
	t_k=45
	while [ "$t_k" -lt 400 ]; do
		W_KILL=$t_k
		t_run "$REL1/install.sh"
		W_KILL=
		t_done=0
		if [ "$RC" = 0 ]; then
			t_done=1
		elif [ "$RC" != 137 ]; then
			t_fail "install killed at step $t_k: exit $RC"
			t_show
			break
		fi
		t_run "$REL1/uninstall.sh"
		t_rc 0 "uninstall after install was killed at step $t_k"
		cmp -s "$W/backup.before" "$t_bk" || t_fail "the user's backup changed (install killed at step $t_k)"
		t_snap "i$t_k"
		t_same before "i$t_k" "install killed at step $t_k"
		[ "$t_done" = 0 ] || break
		t_k=$((t_k + 1))
	done
	[ "$t_k" -gt 50 ] || t_fail "install has only $t_k steps; the loop missed the shortcut"
	t_k=1
	while [ "$t_k" -lt 12 ]; do
		t_run "$REL1/install.sh"
		t_rc 0 "install"
		W_KILL=$t_k
		t_run "$REL1/uninstall.sh"
		W_KILL=
		t_done=0
		if [ "$RC" = 0 ]; then
			t_done=1
		elif [ "$RC" != 137 ]; then
			t_fail "uninstall killed at step $t_k: exit $RC"
			t_show
			break
		else
			t_run "$REL1/uninstall.sh"
			t_rc 0 "uninstall again after a kill at step $t_k"
		fi
		cmp -s "$W/backup.before" "$t_bk" || t_fail "the user's backup changed (uninstall killed at step $t_k)"
		t_snap "u$t_k"
		t_same before "u$t_k" "uninstall killed at step $t_k"
		[ "$t_done" = 0 ] || break
		t_k=$((t_k + 1))
	done
}

# A reinstall or an upgrade while the Home shortcut is already in Steam: install.sh says so,
# both with Steam stopped (it must not claim it added the shortcut) and with Steam running (it
# must not ask for `bathys home add`).
c_home_present() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_run "$REL1/install.sh"
	t_rc 0 "first install"
	t_out "Added the \"Bathysphere\" shortcut to your Steam library."
	cp "$(t_vdf)" "$W/vdf.installed"
	t_run "$REL1/install.sh"
	t_rc 0 "reinstall, Steam stopped"
	t_out "The \"Bathysphere\" shortcut is already in your Steam library."
	t_no_out "Added the \"Bathysphere\" shortcut"
	cmp -s "$(t_vdf)" "$W/vdf.installed" || t_fail "shortcuts.vdf changed on reinstall"
	t_start_steam
	t_run "$REL2/install.sh"
	t_rc 0 "upgrade while Steam runs"
	t_out "The \"Bathysphere\" shortcut is already in your Steam library."
	t_no_out "shortcut was not added"
	t_no_out "bin/bathys home add"
	t_stop_steam
	t_run "$REL2/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "install, reinstall, upgrade, uninstall"
}

# HOME-MANIFEST-RECORD: the backup `bathys home add|remove` makes of an existing shortcuts.vdf is
# recorded by bathys itself before it makes it, with the checksum of the file it copies
# ("removeIf": "unchanged"), and uninstall removes it only while it is unchanged. Also when the
# shortcut is added after the install (Steam was running then), and when Steam wrote a
# shortcuts.vdf after install.sh had recorded the file as one bathys would create.
c_backup_recorded() {
	t_new_world
	t_populate
	t_paths
	t_bk="$(t_vdf).bathysphere-backup"
	t_snap before
	t_sum=$(sha256sum <"$(t_vdf)")
	t_sum=${t_sum%% *}
	t_run "$REL1/install.sh"
	t_rc 0 "install"
	t_there "$t_bk"
	jq -e --arg p "$t_bk" --arg s "$t_sum" \
		'map(select(.file == $p and .removeIf == "unchanged" and .sha256 == $s)) | length == 1' "$T_MANIFEST" >/dev/null ||
		t_fail "the backup is not recorded with its checksum"
	t_manifest_ok
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_out "Nothing left."
	t_snap after
	t_same before after "a backup bathys made"
	# The user changed the backup since: it stays.
	t_run "$REL1/install.sh"
	t_rc 0 "install again"
	printf 'my own notes\n' >>"$t_bk"
	t_run "$REL1/bathys-verify-clean"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall with a changed backup"
	t_out "was changed since, so it stays"
	t_there "$t_bk"
	rm -f "$t_bk"
	t_snap after2
	t_same before after2 "a changed backup"
	# Steam ran during the install; the shortcut is added later with bathys home add.
	t_start_steam
	t_run "$REL1/install.sh"
	t_rc 0 "install while Steam runs"
	t_stop_steam
	t_gone "$t_bk"
	# shellcheck disable=SC2016 # the script expands its own $1
	printf '%s\n' 'exec "$1" home add' >"$W/home-add.sh"
	t_run "$W/home-add.sh" "$T_PREFIX/bin/bathys"
	t_rc 0 "bathys home add after the install"
	t_there "$t_bk"
	t_manifest_ok
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall after a later home add"
	t_out "Nothing left."
	t_snap after3
	t_same before after3 "a shortcut added after the install"
	# An account without shortcuts.vdf at install time: install.sh records the file bathys would
	# create; Steam then writes one of its own before bathys home add runs. Its backup is
	# recorded and removed, and Steam's file (it holds the user's shortcut) stays.
	t_cfg2="$H/.local/share/Steam/userdata/87654321/config"
	rm -rf "$H/.local/share/Steam/userdata/12345678"
	mkdir -p "$t_cfg2"
	t_snap before4
	t_start_steam
	t_run "$REL1/install.sh"
	t_rc 0 "install while Steam runs, no shortcuts.vdf"
	t_stop_steam
	printf '\000shortcuts\000\0000\000\001AppName\000Steam Game\000\010\010\010' >"$t_cfg2/shortcuts.vdf"
	t_run "$W/home-add.sh" "$T_PREFIX/bin/bathys"
	t_rc 0 "bathys home add after Steam wrote shortcuts.vdf"
	t_there "$t_cfg2/shortcuts.vdf.bathysphere-backup"
	t_manifest_ok
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_out "it now holds your shortcuts"
	t_gone "$t_cfg2/shortcuts.vdf.bathysphere-backup"
	tr '\000' '\n' <"$t_cfg2/shortcuts.vdf" | grep -q -x 'Steam Game' || t_fail "Steam's shortcut is gone"
	rm -f "$t_cfg2/shortcuts.vdf"
	t_snap after4
	t_same before4 after4 "a shortcuts.vdf Steam wrote after the install"
}

# A test build carries SOURCE-NOTE: install.sh shows its first line (only that, without control
# characters) before it installs anything; a release without it shows nothing. README.txt names
# the folder by its version placeholder, not by one version.
c_source_note() {
	t_new_world
	t_populate
	t_paths
	t_snap before
	t_copy_release "$REL1" "$W/rel"
	printf 'NOT FOR PUBLICATION: TEST BUILD FROM A DIRTY TREE\033[2J\n\nThe programs in this folder were built from changes.\n' \
		>"$W/rel/SOURCE-NOTE"
	t_payload "$W/rel"
	t_run "$W/rel/install.sh"
	t_rc 0 "install a test build"
	t_out "NOT FOR PUBLICATION: TEST BUILD FROM A DIRTY TREE?[2J"
	t_no_out "The programs in this folder"
	t_no_out "release holds files this installer does not use"
	if grep -q "$(printf '\033')" "$W/out"; then
		t_fail "a control character from SOURCE-NOTE reached the terminal"
	fi
	t_note=$(grep -n -F "NOT FOR PUBLICATION" "$W/out" | head -n 1 | cut -d: -f1)
	t_inst=$(grep -n -F "Installing into" "$W/out" | head -n 1 | cut -d: -f1)
	if [ -z "$t_note" ] || [ -z "$t_inst" ] || [ "$t_note" -ge "$t_inst" ]; then
		t_fail "the SOURCE-NOTE line does not come before the install"
		t_show
	fi
	t_run "$W/rel/uninstall.sh"
	t_rc 0 "uninstall"
	t_run "$REL1/install.sh"
	t_rc 0 "install a release build"
	t_no_out "NOT FOR PUBLICATION"
	t_no_out "SOURCE-NOTE"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall"
	t_snap after
	t_same before after "a test build"
	grep -q -F 'bathysphere-<version>-x86_64' "$INST/README.txt" || t_fail "README.txt does not name bathysphere-<version>-x86_64"
	if grep -q -F '0.1.0' "$INST/README.txt"; then
		t_fail "README.txt names one version"
	fi
}

# Home was added while only Flatpak Steam was there, and a native Steam appeared before the
# uninstall (`bathys home add` prefers it): `bathys home remove` still takes the shortcut out of
# Flatpak Steam, and both Steam folders end as they were.
c_every_root() {
	t_new_world
	t_fp="$H/.var/app/com.valvesoftware.Steam/data/Steam"
	mkdir -p "$t_fp/userdata/12345678/config" "$t_fp/steamapps"
	printf '\000shortcuts\000\0000\000\001AppName\000My Game\000\001Exe\000"/usr/bin/mygame"\000\010\010\010' \
		>"$t_fp/userdata/12345678/config/shortcuts.vdf"
	t_paths
	python3 "$HERE/helpers/snap.py" "$H/.var" >"$W/flatpak.before"
	t_run "$REL1/install.sh"
	t_rc 0 "install with Flatpak Steam only"
	tr '\000' '\n' <"$t_fp/userdata/12345678/config/shortcuts.vdf" | grep -q -e '--bathys-shortcut=home' ||
		t_fail "no Home shortcut in Flatpak Steam's shortcuts.vdf"
	mkdir -p "$H/.local/share/Steam/userdata/12345678/config" "$H/.local/share/Steam/steamapps"
	python3 "$HERE/helpers/snap.py" "$H/.local/share/Steam" >"$W/native.before"
	t_run "$REL1/uninstall.sh"
	t_rc 0 "uninstall after a native Steam appeared"
	t_out "Nothing left."
	python3 "$HERE/helpers/snap.py" "$H/.var" >"$W/flatpak.after"
	python3 "$HERE/helpers/snap.py" "$H/.local/share/Steam" >"$W/native.after"
	cmp -s "$W/flatpak.before" "$W/flatpak.after" || t_fail "Flatpak Steam's folder changed: $(diff "$W/flatpak.before" "$W/flatpak.after" | head -n 4)"
	cmp -s "$W/native.before" "$W/native.after" || t_fail "native Steam's folder changed"
	t_run "$REL1/bathys-verify-clean"
	t_rc 0 "verify-clean"
}

# The root helper's scripts run as root in a user namespace (W_ROOT) and write below the world's
# root SR: the files, their text and modes, what systemd is asked, a second run that changes
# nothing, an update that keeps the approvals, uninstall.sh's note, and an uninstall that leaves
# the root as it was.
c_helper() {
	t_new_world
	t_sysroot
	t_snap before
	W_ROOT=1
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install the helper"
	t_out "Installed the root helper."
	t_mode "$T_HDIR" 700
	t_mode "$T_HBIN" 700
	cmp -s "$REL1/bin/bathys-helper" "$T_HBIN" || t_fail "the helper is not the release's"
	t_check_helper
	[ -L "$T_HLINK" ] || t_fail "the socket is not enabled"
	[ -S "$T_HSOCK" ] || t_fail "the socket does not listen"
	t_mode "$T_HSOCK" 666
	for t_p in "$T_HBIN" "$T_HSERVICE" "$T_HSOCKET" "$T_HPAM"; do
		t_gone "${t_p%/*}/.${t_p##*/}.bathys-new"
	done
	grep -v '^--user' "$S/calls" >"$W/syscalls"
	printf '%s\n' show-environment daemon-reload 'stop bathysphere-helper.service' 'enable bathysphere-helper.socket' \
		'restart bathysphere-helper.socket' >"$W/syscalls.expected"
	cmp -s "$W/syscalls.expected" "$W/syscalls" || t_fail "systemd was asked: $(paste -sd ',' "$W/syscalls")"
	t_snap first
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install the helper again"
	t_out "Updated the root helper."
	t_snap second
	t_same first second "a second install"
	printf '{"1000":{}}' >"$T_HDIR/approvals.json"
	printf '{"at":1}\n' >"$T_HDIR/runs.log"
	chmod 600 "$T_HDIR/approvals.json" "$T_HDIR/runs.log"
	t_run "$REL2/install-helper.sh"
	t_rc 0 "update the helper"
	cmp -s "$REL2/bin/bathys-helper" "$T_HBIN" || t_fail "the update did not replace the helper"
	grep -q -x '{"1000":{}}' "$T_HDIR/approvals.json" || t_fail "the update lost the approvals"
	t_there "$T_HDIR/runs.log"
	W_ROOT=
	t_run "$REL1/uninstall.sh"
	t_out "The root helper is still installed."
	t_out "sudo bash uninstall-helper.sh"
	W_ROOT=1
	t_run "$REL1/uninstall-helper.sh"
	t_rc 0 "uninstall the helper"
	t_out "The root helper is removed, with its approvals and its log."
	t_snap after
	t_same before after "install, update and uninstall of the helper"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 0 "uninstall the helper again"
	t_out "The root helper is not installed."
	W_ROOT=
	t_run "$REL1/uninstall.sh"
	t_no_out "root helper"
}

# Not as root: both scripts refuse and change nothing; usage works without root.
c_helper_user() {
	t_new_world
	t_sysroot
	t_snap before
	for t_s in install-helper.sh uninstall-helper.sh; do
		t_run "$REL1/$t_s"
		t_rc 1 "$t_s as a user"
		t_out "Run it as root: sudo bash $t_s"
		t_run "$REL1/$t_s" --bogus
		t_rc 2 "$t_s --bogus"
		t_out "Usage: sudo bash $t_s"
		t_run "$REL1/$t_s" --help
		t_rc 0 "$t_s --help"
	done
	W_ROOT=1
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install the helper"
	W_ROOT=
	t_snap installed
	t_run "$REL1/uninstall-helper.sh"
	t_rc 1 "uninstall-helper.sh as a user"
	t_snap after
	t_same installed after "uninstall-helper.sh as a user"
	W_ROOT=1
	t_run "$REL1/uninstall-helper.sh"
	t_rc 0 "uninstall the helper"
	t_snap end
	t_same before end "the helper's scripts as a user"
}

# Something planted at a path the scripts write: install-helper.sh changes nothing, never
# follows a link (also not a link at a .bathys-new name, which it replaces), and
# uninstall-helper.sh leaves what is not root's file and says so.
c_helper_planted() {
	t_new_world
	t_sysroot
	W_ROOT=1
	for t_p in "$T_HDIR" "$T_HBIN" "$T_HSERVICE" "$T_HSOCKET" "$T_HPAM"; do
		for t_what in link folder file; do
			[ "$t_p:$t_what" != "$T_HDIR:folder" ] || continue
			# A file root does not own (a hard link to it): only when run.sh runs as root.
			if [ "$t_what" = file ] && { [ ! -f "$T/notmine/file" ] || [ "$t_p" = "$T_HDIR" ]; }; then
				continue
			fi
			[ "$t_p" != "$T_HBIN" ] || mkdir -m 700 "$T_HDIR"
			case $t_what in
			link) ln -s "$O/victim" "$t_p" ;;
			folder) mkdir "$t_p" ;;
			*) ln "$T/notmine/file" "$t_p" ;;
			esac
			t_snap before
			t_run "$REL1/install-helper.sh"
			t_rc 1 "install-helper.sh with a $t_what at $t_p"
			t_out "Nothing was changed."
			t_snap after
			t_same before after "install-helper.sh with a $t_what at $t_p"
			rm -rf "$t_p" "$T_HDIR"
		done
	done
	printf 'data\n' >"$T_HDIR"
	t_run "$REL1/install-helper.sh"
	t_rc 1 "install-helper.sh with a file at the helper's folder"
	rm -f "$T_HDIR"
	t_snap before
	mkdir -m 700 "$T_HDIR"
	for t_p in "$T_HBIN" "$T_HSERVICE" "$T_HSOCKET" "$T_HPAM"; do
		ln -s "$O/victim" "${t_p%/*}/.${t_p##*/}.bathys-new"
	done
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install-helper.sh with links at the .bathys-new names"
	t_check_helper
	grep -q -x victim "$O/victim" || t_fail "the victim file was written to"
	rm "$T_HPAM"
	ln -s "$O/victim" "$T_HPAM"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 1 "uninstall-helper.sh with a link at the PAM file"
	t_out "/etc/pam.d/bathysphere-helper"
	t_gone "$T_HDIR"
	t_gone "$T_HSOCKET"
	t_gone "$T_HSOCK"
	grep -q -x victim "$O/victim" || t_fail "the victim file was changed"
	rm "$T_HPAM"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 0 "uninstall-helper.sh once the link is gone"
	t_snap after
	t_same before after "planted links at the .bathys-new names"
	if [ -f "$T/notmine/file" ]; then
		t_run "$REL1/install-helper.sh"
		t_rc 0 "install the helper"
		rm "$T_HSERVICE"
		ln "$T/notmine/file" "$T_HSERVICE"
		t_run "$REL1/uninstall-helper.sh"
		t_rc 1 "uninstall-helper.sh with a file root does not own"
		t_out "/etc/systemd/system/bathysphere-helper.service"
		grep -q -x 'not root' "$T/notmine/file" || t_fail "the file of another owner was changed"
		rm "$T_HSERVICE"
		t_run "$REL1/uninstall-helper.sh"
		t_rc 0 "uninstall the helper"
	fi
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install the helper"
	mv "$T_HDIR" "$O/helper"
	ln -s "$O/helper" "$T_HDIR"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 1 "uninstall-helper.sh with a link at the helper's folder"
	t_out "/var/lib/bathysphere-helper"
	t_there "$O/helper/bathys-helper"
	rm -r "$T_HDIR" "$O/helper"
	# A folder on the way that is a link, or that others can write to.
	t_snap before
	mv "$SR/etc/pam.d" "$O/pam.d"
	ln -s "$O/pam.d" "$SR/etc/pam.d"
	t_run "$REL1/install-helper.sh"
	t_rc 1 "install-helper.sh with /etc/pam.d a link"
	t_out "/etc/pam.d is not a folder only root can change"
	[ -z "$(ls -A "$O/pam.d")" ] || t_fail "something was written through the linked /etc/pam.d"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 1 "uninstall-helper.sh with /etc/pam.d a link"
	rm "$SR/etc/pam.d"
	mv "$O/pam.d" "$SR/etc/pam.d"
	chmod 775 "$SR/var/lib"
	t_run "$REL1/install-helper.sh"
	t_rc 1 "install-helper.sh with /var/lib writable by its group"
	t_out "/var/lib is not a folder only root can change"
	chmod 755 "$SR/var/lib"
	t_snap after
	t_same before after "unsafe folders on the way"
}

# install-helper.sh killed at each step, then run again or not, then uninstall-helper.sh; and
# uninstall-helper.sh killed at each step, then run again: the root ends as it was.
c_helper_kill() {
	t_new_world
	t_sysroot
	t_snap before
	W_ROOT=1
	t_k=1
	while [ "$t_k" -lt 100 ]; do
		W_KILL=$t_k
		t_run "$REL1/install-helper.sh"
		W_KILL=
		[ "$RC" != 0 ] || break
		if [ "$RC" != 137 ]; then
			t_fail "install-helper.sh killed at step $t_k: exit $RC"
			t_show
			break
		fi
		if [ $((t_k % 2)) = 0 ]; then
			t_run "$REL1/install-helper.sh"
			t_rc 0 "install-helper.sh after a kill at step $t_k"
			t_check_helper
		fi
		t_run "$REL1/uninstall-helper.sh"
		t_rc 0 "uninstall-helper.sh after a kill at step $t_k"
		t_snap "k$t_k"
		t_same before "k$t_k" "install-helper.sh killed at step $t_k"
		t_k=$((t_k + 1))
	done
	[ "$t_k" -gt 10 ] || t_fail "only $t_k install-helper.sh steps"
	t_say "      (install-helper.sh has $((t_k - 1)) steps)"
	t_k=1
	while [ "$t_k" -lt 100 ]; do
		t_run "$REL1/install-helper.sh"
		t_rc 0 "install the helper"
		W_KILL=$t_k
		t_run "$REL1/uninstall-helper.sh"
		W_KILL=
		t_done=0
		if [ "$RC" = 0 ]; then
			t_done=1
		elif [ "$RC" != 137 ]; then
			t_fail "uninstall-helper.sh killed at step $t_k: exit $RC"
			t_show
			break
		fi
		t_run "$REL1/uninstall-helper.sh"
		t_rc 0 "uninstall-helper.sh after a kill at step $t_k"
		t_snap "u$t_k"
		t_same before "u$t_k" "uninstall-helper.sh killed at step $t_k"
		[ "$t_done" = 0 ] || break
		t_k=$((t_k + 1))
	done
	t_say "      (uninstall-helper.sh has $((t_k - 1)) steps)"
}

# A failure fails closed: systemd not answering or a damaged program changes nothing; a systemd
# step that fails after the files are in place removes them again, keeping the approvals.
c_helper_fail() {
	t_new_world
	t_sysroot
	t_snap before
	W_ROOT=1
	for t_c in daemon-reload stop enable restart; do
		: >"$S/fail-$t_c"
		t_run "$REL1/install-helper.sh"
		t_rc 1 "install-helper.sh when systemctl $t_c fails"
		t_out "The helper's files were removed again"
		rm -f "$S/fail-$t_c"
		t_snap "f$t_c"
		t_same before "f$t_c" "install-helper.sh when systemctl $t_c fails"
	done
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install the helper"
	printf '{}' >"$T_HDIR/approvals.json"
	chmod 600 "$T_HDIR/approvals.json"
	: >"$S/fail-restart"
	t_run "$REL2/install-helper.sh"
	t_rc 1 "an update when systemctl restart fails"
	rm -f "$S/fail-restart"
	t_gone "$T_HBIN"
	t_gone "$T_HSOCKET"
	t_gone "$T_HLINK"
	t_there "$T_HDIR/approvals.json"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 0 "uninstall the helper"
	: >"$S/fail-restart"
	: >"$S/fail-disable"
	t_run "$REL1/install-helper.sh"
	t_rc 1 "install-helper.sh when systemctl restart and disable fail"
	t_out "but these are left"
	t_out "/etc/systemd/system/sockets.target.wants/bathysphere-helper.socket"
	rm -f "$S/fail-restart" "$S/fail-disable"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 0 "uninstall the helper"
	: >"$S/down"
	t_run "$REL1/install-helper.sh"
	t_rc 1 "install-helper.sh while systemd does not answer"
	t_out "systemd does not answer"
	rm -f "$S/down"
	t_copy_release "$REL1" "$W/rel"
	printf 'changed\n' >>"$W/rel/bin/bathys-helper"
	t_run "$W/rel/install-helper.sh"
	t_rc 1 "install-helper.sh with a changed program"
	t_out "does not match PAYLOAD.sha256"
	t_snap after
	t_same before after "failed installs"
}

# With SELinux, the program gets the label of programs (bin_t) before it is renamed into place.
c_helper_selinux() {
	t_new_world
	t_sysroot
	mkdir -p "$W/bin" "$SR/sys/fs/selinux"
	printf '#!/bin/sh\nprintf "%%s\\n" "$*" >>"%s/chcon.log"\n' "$W" >"$W/bin/chcon"
	chmod 755 "$W/bin/chcon"
	W_PATH="$W/bin:$T_FAKEPATH"
	W_ROOT=1
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install the helper without SELinux"
	t_gone "$W/chcon.log"
	: >"$SR/sys/fs/selinux/enforce"
	t_run "$REL1/install-helper.sh"
	t_rc 0 "install the helper with SELinux"
	[ "$(cat "$W/chcon.log" 2>/dev/null)" = "-t bin_t -- $T_HDIR/.bathys-helper.bathys-new" ] ||
		t_fail "chcon was not run on the new program: $(cat "$W/chcon.log" 2>/dev/null)"
	t_run "$REL1/uninstall-helper.sh"
	t_rc 0 "uninstall the helper"
}
