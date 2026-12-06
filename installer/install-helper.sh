#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck source-path=SCRIPTDIR
#
# install-helper.sh: install or update Bathysphere's root helper (SPEC §2, §9.4, §12).
#
#   sudo bash install-helper.sh [--help]
#
# Run it as root from the unpacked release folder. It writes only these paths:
#   /var/lib/bathysphere-helper/bathys-helper        the helper (in root's folder, 0700)
#   /etc/systemd/system/bathysphere-helper.service   its service, hardened as SPEC §12 says
#   /etc/systemd/system/bathysphere-helper.socket    its socket /run/bathysphere-helper.sock
#   /etc/pam.d/bathysphere-helper                    how it checks an administrator's password
# then reloads systemd, stops a running helper and enables and restarts the socket (systemd
# links it into sockets.target.wants/). Running it again updates the helper; its approvals and
# its log stay.
#
# It runs only as root, and changes nothing until every check passed: systemd answers; each
# folder from / down to /var/lib, /etc/systemd/system and /etc/pam.d is a real folder that root
# owns and only root can write to; and each path above holds nothing, or a regular file (for
# the helper's folder: a folder) that root owns, never a symbolic link or something of another
# owner. Each file is written to .<name>.bathys-new next to its path, gets its owner and mode
# before anyone else can read it, and is renamed into place, the socket unit last. The copied
# program must match PAYLOAD.sha256. If a step fails after the first file is in place, the
# helper's files are removed again (its approvals and log stay), so nothing is left half
# installed. A program running as you can still change this folder before sudo runs (SPEC §8.1).
#
# Exit codes: 0 installed, 1 failed (nothing changed, or the helper was removed again), 2 usage.

bs_usage() {
	printf '%s\n' \
		"Usage: sudo bash install-helper.sh [--help]" \
		"" \
		"Installs or updates Bathysphere's root helper, which runs the root actions of plugins" \
		"after an administrator approved them in Bathysphere Home. It needs root." \
		"" \
		"To remove it again: sudo bash uninstall-helper.sh"
}

case $0 in */*) bs_self=$0 ;; *) bs_self=./$0 ;; esac
BS_SELF_DIR=$(CDPATH='' cd -P -- "${bs_self%/*}" 2>/dev/null && pwd -P && echo .) || BS_SELF_DIR=
BS_SELF_DIR=${BS_SELF_DIR%'
.'}
if [ -z "$BS_SELF_DIR" ] || [ ! -f "$BS_SELF_DIR/lib/common.sh" ]; then
	printf '%s\n' "Error: cannot find the files next to install-helper.sh. Unpack the release and run: sudo bash install-helper.sh" >&2
	exit 1
fi
# shellcheck source=lib/common.sh
. "$BS_SELF_DIR/lib/common.sh"

# ---------------------------------------------------------------------------------------------

# The four files, each written through bs_hi_put.
# shellcheck disable=SC2317
bs_hi_service() {
	printf '%s\n' \
		'# Bathysphere root helper: written by install-helper.sh, removed by uninstall-helper.sh.' \
		'[Unit]' \
		'Description=Bathysphere root helper' \
		'' \
		'[Service]' \
		'ExecStart=/var/lib/bathysphere-helper/bathys-helper' \
		'CapabilityBoundingSet=CAP_AUDIT_WRITE CAP_DAC_READ_SEARCH CAP_SYS_ADMIN CAP_SYS_PTRACE' \
		'NoNewPrivileges=yes' \
		'ProtectSystem=strict' \
		'ReadWritePaths=/var/lib/bathysphere-helper' \
		'RuntimeDirectory=bathysphere-helper' \
		'RuntimeDirectoryMode=0700' \
		'ProtectHome=yes' \
		'PrivateTmp=yes' \
		'PrivateDevices=yes' \
		'PrivateNetwork=yes' \
		'ProtectKernelTunables=yes' \
		'ProtectKernelModules=yes' \
		'ProtectKernelLogs=yes' \
		'ProtectControlGroups=yes' \
		'ProtectClock=yes' \
		'ProtectHostname=yes' \
		'RestrictAddressFamilies=AF_UNIX AF_NETLINK' \
		'RestrictNamespaces=yes' \
		'RestrictRealtime=yes' \
		'RestrictSUIDSGID=yes' \
		'LockPersonality=yes' \
		'MemoryDenyWriteExecute=yes' \
		'SystemCallArchitectures=native' \
		'SystemCallFilter=@system-service' \
		'SystemCallErrorNumber=EPERM' \
		'UMask=0077'
}

# shellcheck disable=SC2317
bs_hi_socket() {
	printf '%s\n' \
		'# Bathysphere root helper: written by install-helper.sh, removed by uninstall-helper.sh.' \
		'[Unit]' \
		'Description=Bathysphere root helper socket' \
		'' \
		'[Socket]' \
		'ListenStream=/run/bathysphere-helper.sock' \
		'SocketMode=0666' \
		'Accept=no' \
		'' \
		'[Install]' \
		'WantedBy=sockets.target'
}

# shellcheck disable=SC2317
bs_hi_pam() {
	printf '%s\n' \
		'# Bathysphere root helper: written by install-helper.sh, removed by uninstall-helper.sh.' \
		'auth required pam_unix.so' \
		'account required pam_unix.so'
}

# shellcheck disable=SC2317
bs_hi_program() {
	cat -- "$BS_SELF_DIR/bin/bathys-helper"
}

# Path $1 must hold nothing, or what root owns of type $2 (bs_h_kind's letter).
bs_hi_want() {
	bs_h_kind "$1"
	case $BS_HK in none | "$2") ;; *) BS_HI_BAD="$BS_HI_BAD  ${1#"$BS_SYSROOT"}$NL" ;; esac
}

# Write what $3 prints to .<name>.bathys-new next to $1 (a new file only root can read), then
# give it root as owner and mode $2.
bs_hi_put() {
	bs_tmpname "$1"
	bs_step
	rm -f -- "$BS_TN" || bs_die 1 "cannot remove $BS_TN"
	(set -C && "$3" >"$BS_TN") || bs_die 1 "cannot write $BS_TN"
	{ chown 0:0 -- "$BS_TN" && chmod "$2" -- "$BS_TN"; } || bs_die 1 "cannot set the owner and mode of $BS_TN"
}

bs_hi_commit() {
	bs_tmpname "$1"
	bs_step
	mv -f -T -- "$BS_TN" "$1" || bs_die 1 "cannot move $BS_TN into place"
}

bs_hi_systemctl() {
	bs_step
	bs_out=$(bs_systemctl "$@" 2>&1) || {
		bs_err "$bs_out"
		bs_die 1 "systemctl $* failed."
	}
}

# On a failure (bs_die calls it): the .bathys-new files go; once a file was in place, the
# helper's files go too.
# shellcheck disable=SC2317
bs_hi_undo() {
	for bs_hp in "$BS_H_BIN" "$BS_H_PAM" "$BS_H_SERVICE" "$BS_H_SOCKET"; do
		bs_tmpname "$bs_hp"
		bs_h_kind "$BS_TN"
		[ "$BS_HK" != f ] || rm -f -- "$BS_TN"
	done
	if [ "$BS_HI_COMMIT" = 1 ]; then
		BS_H_LEFT=
		bs_h_remove
		if [ -n "$BS_H_LEFT" ]; then
			bs_err "The helper's files were removed again, but these are left (remove them, or run uninstall-helper.sh):"
			printf '%s' "$BS_H_LEFT" >&2
		else
			bs_err "The helper's files were removed again, so nothing is left half installed. Its approvals and log stay."
		fi
	fi
	if [ "$BS_HI_MADE" = 1 ]; then
		rmdir -- "$BS_H_DIR" 2>/dev/null
	fi
}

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
	bs_say "Bathysphere $BS_VERSION root helper installer"
	bs_h_root install-helper.sh
	bs_h_paths
	[ -f "$BS_SELF_DIR/bin/bathys-helper" ] ||
		bs_die 1 "This folder has no bin/bathys-helper. Unpack the release and run install-helper.sh from its folder."
	bs_hi_sum=$(awk '$2 == "bin/bathys-helper" { print $1 }' "$BS_SELF_DIR/PAYLOAD.sha256" 2>/dev/null)
	case $bs_hi_sum in *[!0-9a-f]* | '') bs_hi_sum= ;; esac
	[ "${#bs_hi_sum}" = 64 ] || bs_die 1 "PAYLOAD.sha256 has no checksum for bin/bathys-helper. Download and unpack the release again."
	for bs_d in /var/lib /etc/systemd/system /etc/pam.d; do
		bs_h_safe "$bs_d" || bs_die 1 "$bs_d is not a folder only root can change (each folder on the way must be a real folder that root owns and only root can write to). Nothing was changed."
	done
	BS_HI_BAD=
	bs_hi_want "$BS_H_DIR" d
	bs_hi_dir=$BS_HK
	bs_hi_old=none
	if [ "$bs_hi_dir" = d ]; then
		bs_hi_want "$BS_H_BIN" f
		bs_hi_old=$BS_HK
	fi
	bs_hi_want "$BS_H_PAM" f
	bs_hi_want "$BS_H_SERVICE" f
	bs_hi_want "$BS_H_SOCKET" f
	if [ -n "$BS_HI_BAD" ]; then
		bs_err "These paths hold a symbolic link, a folder or a file that root does not own:"
		printf '%s' "$BS_HI_BAD" >&2
		bs_die 1 "install-helper.sh does not replace them. Nothing was changed. Move them away and run it again."
	fi
	bs_systemctl show-environment >/dev/null 2>&1 || bs_die 1 "systemd does not answer, so the helper's socket cannot be enabled. Nothing was changed."

	# From here on, a failure removes what this run wrote (bs_hi_undo).
	BS_HI_COMMIT=0
	BS_HI_MADE=0
	BS_DIE_HOOK=bs_hi_undo
	if [ "$bs_hi_dir" = none ]; then
		bs_step
		mkdir -m 700 -- "$BS_H_DIR" || bs_die 1 "cannot create $BS_H_DIR"
		BS_HI_MADE=1
	fi
	bs_step
	{ chown 0:0 -- "$BS_H_DIR" && chmod 700 -- "$BS_H_DIR"; } || bs_die 1 "cannot set the owner and mode of $BS_H_DIR"
	bs_hi_put "$BS_H_BIN" 700 bs_hi_program
	bs_hi_got=$(sha256sum <"$BS_TN")
	[ "${bs_hi_got%% *}" = "$bs_hi_sum" ] ||
		bs_die 1 "bin/bathys-helper does not match PAYLOAD.sha256: the download is damaged or was changed. Download and unpack the release again."
	# SELinux (Bazzite): systemd runs only programs labelled as such, and /var/lib's label is for data.
	if [ -e "$BS_SYSROOT/sys/fs/selinux/enforce" ]; then
		bs_step
		chcon -t bin_t -- "$BS_TN" || bs_die 1 "cannot label $BS_TN for SELinux"
	fi
	bs_hi_put "$BS_H_PAM" 644 bs_hi_pam
	bs_hi_put "$BS_H_SERVICE" 644 bs_hi_service
	bs_hi_put "$BS_H_SOCKET" 644 bs_hi_socket
	BS_HI_COMMIT=1
	for bs_hp in "$BS_H_BIN" "$BS_H_PAM" "$BS_H_SERVICE" "$BS_H_SOCKET"; do
		bs_hi_commit "$bs_hp"
	done
	bs_hi_systemctl daemon-reload
	# A helper that still runs exits now, so the next request starts the new one.
	bs_hi_systemctl stop "$BS_H_SERVICE_NAME"
	bs_hi_systemctl enable "$BS_H_SOCKET_NAME"
	bs_hi_systemctl restart "$BS_H_SOCKET_NAME"
	BS_DIE_HOOK=

	if [ "$bs_hi_old" = f ]; then
		bs_say "Updated the root helper. Its approvals are kept."
	else
		bs_say "Installed the root helper."
	fi
	bs_say "Its socket /run/bathysphere-helper.sock is enabled: plugins can ask to run their root actions,"
	bs_say "and an administrator approves each one in Bathysphere Home."
	bs_say "To remove it again: sudo bash uninstall-helper.sh"
	exit 0
}

main "$@"
