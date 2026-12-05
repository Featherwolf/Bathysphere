#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck source-path=SCRIPTDIR
#
# installer/test/run.sh: every installer test, with one command.
#
#   sh installer/test/run.sh [CASE...]
#
#   1. shellcheck -s sh on the device scripts and on these tests.
#   2. lib/manifest.awk against Python's json module (fixed cases, a fuzz run, the writer and
#      every other mode), under mawk, gawk and busybox awk when they are installed, and the
#      system awk. The decoded paths are evaluated by dash and bash and compared byte for byte.
#   3. Every case in cases.sh (or only the CASEs named), under bash and under dash. bash runs
#      with gawk, dash with mawk; the manifest cases run once more with busybox awk.
#
# The cases use a fake release built here (stub binaries, test/fakes/), a temporary HOME whose
# name has a space, XDG_RUNTIME_DIR, a fake `systemctl --user` and a fake Steam process (a copy
# of sleep named steam). Everything runs as uid 1000 in new user, PID and mount namespaces
# (unshare), so the scripts' process checks and signals only ever meet the test's own fake
# processes, and read-only folders are really read-only.
#
# Needs: bash, dash, python3, jq, shellcheck, unshare (util-linux 2.38 or later), sha256sum.
# Optional: gawk, mawk, busybox. TMPDIR picks the place for temporary files (default /tmp).

HERE=$(cd -P "$(dirname "$0")" && pwd -P) || exit 1
INST=$(cd -P "$HERE/.." && pwd -P) || exit 1
REPO=$(cd -P "$INST/.." && pwd -P) || exit 1
export REPO

if [ "${BATHYS_INSTALLER_TEST_INNER:-}" != 1 ]; then
	for t_tool in bash dash python3 jq shellcheck unshare sha256sum; do
		command -v "$t_tool" >/dev/null 2>&1 || {
			echo "run.sh needs $t_tool" >&2
			exit 1
		}
	done
	T=$(mktemp -d "${TMPDIR:-/tmp}/bathys-installer-test.XXXXXX") || exit 1
	if [ "$(id -u)" = 0 ]; then
		mkdir "$T/notmine" && printf 'not root\n' >"$T/notmine/file" && chmod 666 "$T/notmine/file" &&
			chown 4242:4242 "$T/notmine" "$T/notmine/file"
	fi
	BATHYS_INSTALLER_TEST_INNER=1
	BATHYS_INSTALLER_TEST_T=$T
	export BATHYS_INSTALLER_TEST_INNER BATHYS_INSTALLER_TEST_T
	unshare --user --map-user=1000 --map-group=1000 --pid --fork --mount --mount-proc \
		python3 "$HERE/helpers/reaper.py" sh "$HERE/run.sh" "$@"
	t_rc=$?
	if [ "$t_rc" = 0 ] && [ -z "${KEEP:-}" ]; then
		chmod -R u+rwx "$T" 2>/dev/null
		rm -rf "$T"
	else
		echo "Test files kept in $T"
	fi
	exit "$t_rc"
fi

T=$BATHYS_INSTALLER_TEST_T
T_OIFS=$IFS
# shellcheck source=lib.sh
. "$HERE/lib.sh"
# shellcheck source=cases.sh
. "$HERE/cases.sh"

t_say() { printf '%s\n' "$*"; }

T_TOTAL_FAIL=0
T_RESULTS=

t_record() {
	if [ "$2" = 0 ]; then
		T_RESULTS="${T_RESULTS}ok   $1$NL_T"
	else
		T_RESULTS="${T_RESULTS}FAIL $1$NL_T"
		T_TOTAL_FAIL=$((T_TOTAL_FAIL + 1))
	fi
}
NL_T='
'

t_say "== shellcheck"
if shellcheck -s sh -x "$INST/install.sh" "$INST/uninstall.sh" "$INST/bathys-verify-clean" "$INST/install-helper.sh" \
	"$INST/uninstall-helper.sh" "$INST/lib/common.sh" "$INST/lib/verify.sh" "$HERE/run.sh" "$HERE/lib.sh" "$HERE/cases.sh" \
	"$HERE/fakes/systemctl" "$HERE/fakes/bathys-hostd"; then
	t_record shellcheck 0
else
	t_record shellcheck 1
fi
head -n 2 "$INST/install.sh" "$INST/uninstall.sh" "$INST/bathys-verify-clean" "$INST/install-helper.sh" "$INST/uninstall-helper.sh" |
	grep -c 'SPDX-License-Identifier: GPL-2.0-or-later' |
	grep -qx 5 || { t_say "    FAIL: a script lacks its shebang + SPDX header"; t_record headers 1; }
head -n 1 "$INST/README.md" | grep -qx '<!-- SPDX-License-Identifier: GPL-2.0-or-later -->' ||
	{ t_say "    FAIL: README.md lacks its SPDX line"; t_record headers 1; }

T_AWKS=
for t_a in mawk gawk "busybox awk" awk; do
	t_cmd=${t_a%% *}
	command -v "$t_cmd" >/dev/null 2>&1 || continue
	if [ "$t_a" = "busybox awk" ] && ! busybox awk 'BEGIN{}' 2>/dev/null; then
		continue
	fi
	T_AWKS="$T_AWKS$t_a$NL_T"
done
t_say "== lib/manifest.awk"
IFS=$NL_T
for t_a in $T_AWKS; do
	IFS=$T_OIFS
	if python3 "$HERE/helpers/awktest.py" "$t_a"; then
		t_record "awk parser ($t_a)" 0
	else
		t_record "awk parser ($t_a)" 1
	fi
	IFS=$NL_T
done
IFS=$T_OIFS

# The fake bin folder and one folder per awk, each with only `awk` in it.
mkdir -p "$T/fakebin" "$T/steambin"
cp "$HERE/fakes/systemctl" "$T/fakebin/systemctl"
printf '#!/bin/sh\nexit 0\n' >"$T/fakebin/bwrap"
chmod 755 "$T/fakebin/systemctl" "$T/fakebin/bwrap"
cp "$(command -v sleep)" "$T/steambin/steam"
for t_a in mawk gawk busybox; do
	mkdir -p "$T/awk-$t_a"
	if command -v "$t_a" >/dev/null 2>&1; then
		if [ "$t_a" = busybox ]; then
			printf '#!/bin/sh\nexec busybox awk "$@"\n' >"$T/awk-$t_a/awk"
			chmod 755 "$T/awk-$t_a/awk"
		else
			ln -s "$(command -v "$t_a")" "$T/awk-$t_a/awk"
		fi
	fi
done

REL1="$T/rel/my downloads/bathysphere-0.1.0-x86_64"
REL2="$T/rel/my downloads/bathysphere-0.2.0-x86_64"
t_build_release 0.1.0 "$REL1" 1
t_build_release 0.2.0 "$REL2" 2

T_SELECTED=$*
[ -n "$T_SELECTED" ] || T_SELECTED=$T_CASES

t_run_case() {
	# $1 case, $2 shell, $3 awk folder name
	T_CASE=$1
	T_SH=$2
	T_SHN="$2-$3"
	if [ ! -e "$T/awk-$3/awk" ]; then
		return 0
	fi
	# shellcheck disable=SC2031 # PATH is read here, not changed
	T_FAKEPATH="$T/fakebin:$T/awk-$3:$PATH"
	t_say "== $1 ($2, $3)"
	(
		T_CASE_FAILED=0
		if ! command -v "c_$1" >/dev/null 2>&1; then
			t_say "    FAIL: there is no case named $1"
			exit 1
		fi
		"c_$1"
		t_cleanup_world
		exit "$T_CASE_FAILED"
	)
	t_record "$1 ($2, $3)" $?
}

for t_sh in bash dash; do
	case $t_sh in bash) t_awk=gawk ;; *) t_awk=mawk ;; esac
	[ -e "$T/awk-$t_awk/awk" ] || t_awk=mawk
	for t_c in $T_SELECTED; do
		t_run_case "$t_c" "$t_sh" "$t_awk"
		case $t_c in manifest_forms | corrupt | hostile | fresh)
			t_run_case "$t_c" "$t_sh" busybox
			;;
		esac
	done
done

t_say ""
t_say "== summary"
printf '%s' "$T_RESULTS"
if [ "$T_TOTAL_FAIL" -gt 0 ]; then
	t_say "$T_TOTAL_FAIL failed"
	exit 1
fi
t_say "all passed"
exit 0
