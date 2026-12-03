#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
#
# bathys-probe.sh: Bathysphere tester kit v0, a read-only device probe.
#
#   sh bathys-probe.sh             asks before it starts, shows the report, asks before packing it
#   sh bathys-probe.sh --dry-run   lists what it would look at; writes nothing
#   sh bathys-probe.sh --yes       answers yes to every question (for scripted runs)
#
# Promises (README.md explains them in plain words, and test/ checks them):
#   * needs no root, never calls sudo, pkexec or a polkit action, and refuses to run as root;
#   * writes only ~/bathys-probe-<time>/ and ~/bathys-probe-<time>.tar.gz;
#   * never starts, stops or restarts Steam or any service, and never wakes a D-Bus service: it
#     asks the bus daemon whether a name has an owner before it talks to that name;
#   * never creates Steam's debug flag file and never connects to any port (it reads the
#     kernel's socket table instead);
#   * never opens Decky Loader's files for writing;
#   * makes no network requests;
#   * reads only the facts the report lists, then runs a redaction pass over every output file.
#
# Written for POSIX sh. It must run under dash and bash ("sh bathys-probe.sh" also works when
# the login shell is fish). No arrays, no `local`, no here-documents (bash may back those with
# temporary files outside the output directory).
#
# BATHYS_PROBE_ROOT=<dir> makes every /sys, /proc, /etc, /usr, /var, /run, /tmp,
# $XDG_RUNTIME_DIR and $HOME lookup read below <dir>. Only the tests in test/ set it.

PROBE_VERSION=0.1.0
REPORT_SCHEMA=bathys-probe-report/0
CHECKLIST_SCHEMA=bathys-tester-checklist/1

LC_ALL=C
export LC_ALL
# Keep child programs plain and unpaged, and stop GLib tools from starting helper daemons.
SYSTEMD_PAGER='cat'
SYSTEMD_COLORS=0
PAGER='cat'
NO_COLOR=1
COLUMNS=4000
GIO_USE_VFS=local
GSETTINGS_BACKEND=memory
PYTHONDONTWRITEBYTECODE=1
export SYSTEMD_PAGER SYSTEMD_COLORS PAGER NO_COLOR COLUMNS GIO_USE_VFS GSETTINGS_BACKEND PYTHONDONTWRITEBYTECODE
umask 077

NL='
'
TAB=$(printf '\t')
US=$(printf '\037')
WS=" $TAB"
TILDE='~'

R=${BATHYS_PROBE_ROOT:-}
R=${R%/}

# ---------------------------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------------------------

say() { printf '%s\n' "$*"; }

have() { command -v "$1" >/dev/null 2>&1; }

now_s() { date +%s 2>/dev/null || echo 0; }

lower() { printf '%s' "$1" | tr '[:upper:]' '[:lower:]'; }

is_int() {
  case ${1#-} in '' | *[!0-9]*) return 1 ;; esac
  return 0
}

# ladd VAR VALUE: append VALUE and a newline to the variable named VAR (VAR is always a literal
# name from this script; VALUE is never parsed as code).
ladd() {
  _la_v=$2
  eval "$1=\"\${$1}\${_la_v}\${NL}\""
}

T0=$(now_s)
BUDGET=100 # seconds of probing after which slow external commands are skipped
BUDGET_SKIPS=0
TIMEOUT_K=0

# run_t SECONDS CMD...: run an external command with a time limit and inside the time budget.
run_t() {
  _rt_s=$1
  shift
  if [ $(($(now_s) - T0)) -ge "$BUDGET" ]; then
    BUDGET_SKIPS=$((BUDGET_SKIPS + 1))
    return 124
  fi
  if [ "$TIMEOUT_K" = 1 ]; then
    timeout -k 2 "$_rt_s" "$@"
  elif have timeout; then
    timeout "$_rt_s" "$@"
  else
    "$@"
  fi
}

# rd FILE: first line of a regular, readable file into $_v (trimmed, at most 200 characters,
# non-printable characters replaced); "" if missing. Uses no subprocess in the common case.
rd() {
  _v=
  if [ -f "$1" ] && [ -r "$1" ]; then
    { IFS= read -r _v || :; } 2>/dev/null <"$1"
  fi
  case $_v in *[![:print:]]*) _v=$(printf '%s' "$_v" | tr -c '[:print:]' ' ') ;; esac
  _v=${_v#"${_v%%[! ]*}"}
  _v=${_v%"${_v##*[! ]}"}
  if [ "${#_v}" -gt 200 ]; then _v=$(printf '%.200s' "$_v"); fi
}

# rd_full FILE: first line into $_v, untouched (internal parsing only, never written as is).
rd_full() {
  _v=
  if [ -f "$1" ] && [ -r "$1" ]; then
    { IFS= read -r _v || :; } 2>/dev/null <"$1"
  fi
}

# small FILE MAXBYTES: true if FILE is a regular, readable file of at most MAXBYTES; its size is
# then in $_sz. Every file that Steam, Decky, a session script or another program writes goes
# through this before it is read, so a huge or endless file cannot stall the probe or fill memory.
small() {
  _sz=
  _sm_max=$2
  [ -f "$1" ] && [ -r "$1" ] || return 1
  _sm_l=$(ls -lnL -- "$1" 2>/dev/null) || return 1
  _sm_f=$-
  set -f
  # shellcheck disable=SC2086 # split the ls line into fields on purpose
  set -- $_sm_l
  case $_sm_f in *f*) ;; *) set +f ;; esac
  [ $# -ge 5 ] && is_int "$5" || return 1
  _sz=$5
  [ "$_sz" -le "$_sm_max" ]
}

# rd_cap FILE: rd for a small file that is not a kernel file (at most 64 KiB, else "").
rd_cap() {
  _v=
  if small "$1" 65536; then rd "$1"; fi
}

# drop FILE...: delete temporary files of the output folder. They are emptied first, so even if
# rm fails nothing unredacted is left in them. (`true`, not `:`, so that a failed redirection can
# never end the script: POSIX shells exit on a redirection error of a special built-in.)
drop() {
  for _dp in "$@"; do
    [ -e "$_dp" ] || continue
    true >"$_dp" 2>/dev/null
    rm -f -- "$_dp" 2>/dev/null
  done
}

# tilde PATH: $_tp = PATH with your home folder written as ~ (also /home/<user> and
# /var/home/<user>), so that no path in the report depends on the redaction pass alone.
tilde() {
  _tp=$1
  for _td_h in "$HOME" "/var/home/$U_NAME" "/home/$U_NAME"; do
    case $_td_h in '' | / | /home/ | /var/home/) continue ;; esac
    case $_tp in
      "$_td_h") _tp='~' ;;
      "$_td_h"/*) _tp="~${_tp#"$_td_h"}" ;;
    esac
  done
}

# lp PATH: the logical path for the report (the fake-root prefix removed). Sets $_lp.
lp() { _lp=${1#"$R"}; }

_tri() {
  _d=0
  case $1 in r??) _d=4 ;; esac
  case $1 in ?w?) _d=$((_d + 2)) ;; esac
  case $1 in ??[xst]) _d=$((_d + 1)) ;; esac
}

# perm FILE: sets $_mode (octal, e.g. 0644 or 4755), $_own (root|you|other) and $_wr (1 if
# every user may read it). Returns 1 if the file does not exist.
perm() {
  _mode='' _own='' _wr=0
  [ -e "$1" ] || return 1
  _pl=$(ls -ldnL -- "$1" 2>/dev/null) || return 1
  _pm_f=$-
  set -f
  # shellcheck disable=SC2086 # split the ls line into fields on purpose
  set -- $_pl
  case $_pm_f in *f*) ;; *) set +f ;; esac
  [ $# -ge 3 ] || return 1
  _pp=${1#?}
  case $_pp in *[.+@]) _pp=${_pp%?} ;; esac
  [ ${#_pp} -eq 9 ] || return 1
  _pu=${_pp%??????}
  _prest=${_pp#???}
  _pg=${_prest%???}
  _po=${_prest#???}
  _psp=0
  case $_pu in ??[sS]) _psp=$((_psp + 4)) ;; esac
  case $_pg in ??[sS]) _psp=$((_psp + 2)) ;; esac
  case $_po in ??[tT]) _psp=$((_psp + 1)) ;; esac
  _tri "$_pu"
  _mode=$_psp$_d
  _tri "$_pg"
  _mode=$_mode$_d
  _tri "$_po"
  _mode=$_mode$_d
  case $_po in r??) _wr=1 ;; esac
  if [ "$3" = 0 ]; then
    _own=root
  elif [ "$3" = "$ME_UID" ]; then
    _own=you
  else
    _own=other
  fi
  return 0
}

# age FILE: seconds since FILE was modified into $_age ("" if unknown).
age() {
  _age=
  _am=$(stat -c %Y -- "$1" 2>/dev/null) || _am=$(date -r "$1" +%s 2>/dev/null) || return 0
  is_int "$_am" || return 0
  _age=$(($(now_s) - _am))
  [ "$_age" -ge 0 ] || _age=0
}

# safe_token VALUE: $_t = VALUE if it is a short plain token, else "".
safe_token() {
  _t=$1
  case $_t in '' | *[!A-Za-z0-9_.:@+,=-]*) _t= ;; esac
  [ "${#_t}" -le 64 ] || _t=
}

# ---------------------------------------------------------------------------------------------
# Output writers: report.json on fd 3, the body of report.txt on fd 4
# ---------------------------------------------------------------------------------------------

_JS= # one character per open container: 1 = empty so far, 0 = has members
_JI=

j_sep() {
  case $_JS in
    *1)
      _JS=${_JS%1}0
      printf '\n%s' "$_JI" >&3
      ;;
    *0) printf ',\n%s' "$_JI" >&3 ;;
  esac
}
j_key() { if [ -n "$1" ]; then printf '"%s": ' "$1" >&3; fi; }
j_open() {
  j_sep
  j_key "$1"
  printf '{' >&3
  _JS=${_JS}1
  _JI="$_JI  "
}
j_aopen() {
  j_sep
  j_key "$1"
  printf '[' >&3
  _JS=${_JS}1
  _JI="$_JI  "
}
j_end() {
  _JI=${_JI%  }
  case $_JS in
    *0) printf '\n%s%s' "$_JI" "$1" >&3 ;;
    *) printf '%s' "$1" >&3 ;;
  esac
  _JS=${_JS%?}
}
j_close() { j_end '}'; }
j_aclose() { j_end ']'; }
j_esc() {
  case $1 in
    *[!A-Za-z0-9\ ._:/,=+@~%\#\(\)\'-]*)
      _e=$(printf '%s' "$1" | tr -c '[:print:]' '?' | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g')
      ;;
    *) _e=$1 ;;
  esac
}
j_str() {
  j_sep
  j_key "$1"
  j_esc "$2"
  printf '"%s"' "$_e" >&3
}
j_null() {
  j_sep
  j_key "$1"
  printf 'null' >&3
}
# j_strn KEY VALUE: a string, or null when VALUE is empty.
j_strn() { if [ -n "$2" ]; then j_str "$1" "$2"; else j_null "$1"; fi; }
j_num() {
  j_sep
  j_key "$1"
  if is_int "$2"; then
    _jn=${2#-}
    while :; do
      case $_jn in 0?*) _jn=${_jn#0} ;; *) break ;; esac
    done
    case $2 in -*) _jn=-$_jn ;; esac
    printf '%s' "$_jn" >&3
  else
    printf 'null' >&3
  fi
}
# j_bool KEY VALUE: true for true/yes/1, false for false/no/0, null otherwise.
j_bool() {
  j_sep
  j_key "$1"
  case $2 in
    true | yes | 1) printf 'true' >&3 ;;
    false | no | 0) printf 'false' >&3 ;;
    *) printf 'null' >&3 ;;
  esac
}
# j_test KEY TEST...: true or false from a test command, e.g. j_test present [ -n "$x" ].
j_test() {
  _jt_k=$1
  shift
  if "$@"; then j_bool "$_jt_k" true; else j_bool "$_jt_k" false; fi
}
# j_strs KEY LIST: array of strings from a newline-separated LIST.
j_strs() {
  j_aopen "$1"
  _jl_old=$IFS
  _jl_f=$-
  IFS=$NL
  set -f
  for _jl_i in $2; do
    IFS=$_jl_old
    j_str "" "$_jl_i"
    IFS=$NL
  done
  case $_jl_f in *f*) ;; *) set +f ;; esac
  IFS=$_jl_old
  j_aclose
}

t() { printf '%s\n' "$*" >&4; }
t_head() {
  printf '\n== %s ==\n' "$1" >&4
}
# t_kv LABEL VALUE [MEANING]
t_kv() {
  printf '%s: %s\n' "$1" "$2" >&4
  if [ -n "${3:-}" ]; then printf '    What this means: %s\n' "$3" >&4; fi
}
t_note() { printf '    %s\n' "$*" >&4; }

# jfile KEY FILE [value|novalue]: {path, exists, mode, owner, worldReadable, value}. The value
# is read only when every user may read the file and "novalue" was not given. Also writes one
# line to report.txt.
jfile() {
  _jf_k=$1
  _jf_f=$2
  _jf_m=${3:-value}
  lp "$_jf_f"
  _jf_l=$_lp
  j_open "$_jf_k"
  j_str path "$_jf_l"
  if perm "$_jf_f"; then
    j_bool exists true
    j_str mode "$_mode"
    j_str owner "$_own"
    j_bool worldReadable "$_wr"
    if [ "$_jf_m" = value ] && [ "$_wr" = 1 ] && [ -f "$_jf_f" ]; then
      rd "$_jf_f"
      j_str value "$_v"
      t_note "$_jf_l: mode $_mode, owner $_own, value $_v"
    else
      j_null value
      if [ "$_wr" = 1 ]; then
        t_note "$_jf_l: mode $_mode, owner $_own (value not read)"
      else
        t_note "$_jf_l: mode $_mode, owner $_own (only $_own can read it; not read)"
      fi
    fi
  else
    j_bool exists false
    j_null value
  fi
  j_close
}

# jfile_e: like jfile, but writes nothing when the file does not exist.
jfile_e() { if [ -e "$2" ]; then jfile "$@"; fi; }

# ---------------------------------------------------------------------------------------------
# Package versions, D-Bus and systemd helpers (all read-only)
# ---------------------------------------------------------------------------------------------

PKG_DBS=
pkg_init() {
  _pdb=
  if [ -f "$R/etc/pacman.conf" ]; then
    _pdb=$(sed -n 's/^[[:space:]]*DBPath[[:space:]]*=[[:space:]]*\([^[:space:]]*\).*/\1/p' "$R/etc/pacman.conf" 2>/dev/null | head -n 1)
  fi
  # SteamOS keeps its pacman database in the read-only image (/usr/lib/holo/pacmandb).
  for _pd in "$_pdb" /usr/lib/holo/pacmandb /var/lib/pacman; do
    [ -n "$_pd" ] || continue
    _pd=${_pd%/}
    [ -d "$R$_pd/local" ] || continue
    case "$NL$PKG_DBS" in *"$NL$R$_pd/local$NL"*) continue ;; esac
    PKG_DBS="$PKG_DBS$R$_pd/local$NL"
  done
}

# pkgver NAME: $_pv = installed version ("" if none), $_ps = pacman|rpm|dpkg|"".
pkgver() {
  _pv=
  _ps=
  _pk_n=$1
  _pk_old=$IFS
  _pk_f=$-
  IFS=$NL
  set -f
  # shellcheck disable=SC2086 # newline-separated list of database directories
  set -- $PKG_DBS
  set +f
  IFS=$_pk_old
  for _pk_db in "$@"; do
    for _pk_d in "$_pk_db/$_pk_n"-*; do
      [ -f "$_pk_d/desc" ] || continue
      _pk_nv=$(sed -n -e '/^%NAME%$/{n;p;}' -e '/^%VERSION%$/{n;p;}' "$_pk_d/desc" 2>/dev/null)
      [ "${_pk_nv%%"$NL"*}" = "$_pk_n" ] || continue
      _pv=${_pk_nv#*"$NL"}
      _ps=pacman
      case $_pk_f in *f*) set -f ;; esac
      return 0
    done
  done
  # Only a system rpm database, named with --dbpath: Debian's rpm defaults to ~/.rpmdb and
  # creates it on the first query, and this probe writes nothing but its report.
  _pk_rdb=
  for _pk_r in /usr/lib/sysimage/rpm /var/lib/rpm; do
    if [ -f "$R$_pk_r/rpmdb.sqlite" ] || [ -f "$R$_pk_r/Packages" ] || [ -f "$R$_pk_r/Packages.db" ]; then
      _pk_rdb=$R$_pk_r
      break
    fi
  done
  if [ -n "$_pk_rdb" ] && have rpm; then
    if _pk_o=$(run_t 5 rpm --dbpath "$_pk_rdb" -q --qf '%{VERSION}-%{RELEASE}' "$_pk_n" 2>/dev/null); then
      case $_pk_o in '' | *' '*) ;; *)
        _pv=$_pk_o
        _ps=rpm
        ;;
      esac
    fi
  fi
  if [ -z "$_pv" ] && have dpkg-query; then
    # shellcheck disable=SC2016 # ${Version} is dpkg-query's format syntax
    if _pk_o=$(run_t 5 dpkg-query -W -f='${Version}' "$_pk_n" 2>/dev/null); then
      case $_pk_o in '' | *' '* | *'$'*) ;; *)
        _pv=$_pk_o
        _ps=dpkg
        ;;
      esac
    fi
  fi
  case $_pk_f in *f*) set -f ;; esac
  [ -n "$_pv" ]
}

SESSION_BUS=no
# bus_owned user|system NAME: $_owned = yes|no|unknown, $_btool = busctl|gdbus|none.
# Only the bus daemon is asked (NameHasOwner), which never starts a service.
bus_owned() {
  _owned=unknown
  _btool=none
  if [ "$1" = user ] && [ "$SESSION_BUS" != yes ]; then return 0; fi
  if have busctl; then
    _btool=busctl
    _bo=$(run_t 5 busctl "--$1" --allow-interactive-authorization=no call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s "$2" 2>/dev/null) || return 0
    case $_bo in "b true") _owned=yes ;; "b false") _owned=no ;; esac
  elif have gdbus; then
    _btool=gdbus
    if [ "$1" = user ]; then _bb=--session; else _bb=--system; fi
    _bo=$(run_t 5 gdbus call "$_bb" --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.NameHasOwner "$2" 2>/dev/null) || return 0
    case $_bo in "(true,)") _owned=yes ;; "(false,)") _owned=no ;; esac
  fi
  return 0
}

# Parsers for `busctl introspect` and `gdbus introspect`. Output lines, separated by \037:
# I iface | P name signature value flags | M name. Only com.steampowered.* interfaces.
# shellcheck disable=SC2016 # an awk program, not shell
AWK_BUSCTL='
function trim(x) { sub(/^[ \t]+/, "", x); sub(/[ \t]+$/, "", x); return x }
NR == 1 {
  t = index($0, "TYPE"); s = index($0, "SIGNATURE"); v = index($0, "RESULT/VALUE"); f = index($0, "FLAGS")
  if (!t || !s || !v || !f) exit 1
  next
}
{
  name = trim(substr($0, 1, t - 1)); type = trim(substr($0, t, s - t))
  sig = trim(substr($0, s, v - s)); val = trim(substr($0, v, f - v)); fl = trim(substr($0, f))
  gsub(/[^ -~]/, "?", val)
  if (type == "interface") { keep = (name ~ /^com\.steampowered\./); if (keep) print "I" us name; next }
  if (!keep) next
  sub(/^\./, "", name)
  if (type == "property") print "P" us name us sig us val us fl
  else if (type == "method") print "M" us name
}'
# shellcheck disable=SC2016 # an awk program, not shell
AWK_GDBUS='
function trim(x) { sub(/^[ \t]+/, "", x); sub(/[ \t]+$/, "", x); return x }
/^[ \t]*interface [^ ]+ \{/ { keep = ($2 ~ /^com\.steampowered\./); sect = ""; if (keep) print "I" us $2; next }
!keep { next }
/^[ \t]*methods:/ { sect = "m"; next }
/^[ \t]*signals:/ { sect = "s"; next }
/^[ \t]*properties:/ { sect = "p"; next }
/^[ \t]*};/ { keep = 0; next }
sect == "m" && /^[ \t]*[A-Za-z0-9_]+\(/ { n = $1; sub(/\(.*/, "", n); print "M" us n; next }
sect == "p" && /^[ \t]*(readonly|readwrite|writeonly) / {
  line = trim($0); val = ""
  i = index(line, " = "); if (i > 0) { val = substr(line, i + 3); sub(/;$/, "", val) }
  gsub(/[^ -~]/, "?", val)
  print "P" us $3 us $2 us val us $1
}'

# units_show user|system UNIT...: "unit<US>load<US>active<US>sub<US>file" lines on stdout.
units_show() {
  _us_scope=$1
  shift
  have systemctl || return 1
  run_t 8 systemctl "--$_us_scope" --no-pager show -p Id,LoadState,ActiveState,SubState,UnitFileState -- "$@" 2>/dev/null |
    awk -v us="$US" 'BEGIN { RS = "" }
      { id = ""; l = ""; a = ""; s = ""; f = ""
        n = split($0, x, "\n")
        for (i = 1; i <= n; i++) { k = x[i]; v = k; sub(/=.*/, "", k); sub(/^[^=]*=/, "", v)
          if (k == "Id") id = v; else if (k == "LoadState") l = v; else if (k == "ActiveState") a = v
          else if (k == "SubState") s = v; else if (k == "UnitFileState") f = v }
        if (id != "") print id us l us a us s us f }'
}

UNITS= # lines: scope<US>unit<US>load<US>active<US>sub<US>file
# unit_state SCOPE UNIT: $_ul (load), $_ua (active), $_usub, $_uf (unit file state); "" if unknown.
unit_state() {
  _ul=
  _ua=
  _usub=
  _uf=
  _ust_old=$IFS
  _ust_f=$-
  IFS=$NL
  set -f
  for _ust_l in $UNITS; do
    case $_ust_l in
      "$1$US$2$US"*)
        IFS=$US
        # shellcheck disable=SC2086 # fields separated by \037
        set -- $_ust_l
        _ul=${3:-}
        _ua=${4:-}
        _usub=${5:-}
        _uf=${6:-}
        break
        ;;
    esac
  done
  case $_ust_f in *f*) ;; *) set +f ;; esac
  IFS=$_ust_old
}

# ---------------------------------------------------------------------------------------------
# The probes. Each one reads, writes its JSON section and its part of report.txt.
# ---------------------------------------------------------------------------------------------

probe_device() {
  t_head "Device"
  _dd="$R/sys/class/dmi/id"
  j_open device
  j_open dmi
  # Never product_serial, board_serial, chassis_serial, product_uuid or chassis_asset_tag.
  for _dk in sys_vendor product_name product_family product_version board_vendor board_name bios_version; do
    rd "$_dd/$_dk"
    j_strn "$_dk" "$_v"
    case $_dk in
      sys_vendor) DMI_VENDOR=$_v ;;
      product_name) DMI_PRODUCT=$_v ;;
      board_name) DMI_BOARD=$_v ;;
      bios_version) DMI_BIOS=$_v ;;
    esac
  done
  j_close
  [ -n "$DMI_VENDOR" ] || {
    rd "$_dd/board_vendor"
    DMI_VENDOR=$_v
  }
  [ -n "$DMI_PRODUCT" ] || DMI_PRODUCT=$DMI_BOARD
  case "$DMI_VENDOR/$DMI_PRODUCT" in
    Valve/Jupiter) DEV_NAME="Steam Deck LCD" ;;
    Valve/Galileo) DEV_NAME="Steam Deck OLED" ;;
    "ONE-NETBOOK/ONEXPLAYER 3"*) DEV_NAME="ONEXPLAYER 3" ;;
    ASUSTeK*/*"ROG Ally X"*) DEV_NAME="ASUS ROG Ally X" ;;
    ASUSTeK*/*"ROG Ally"*) DEV_NAME="ASUS ROG Ally" ;;
    /) DEV_NAME="unknown device" ;;
    *) DEV_NAME="$DMI_VENDOR $DMI_PRODUCT" ;;
  esac
  j_str model "$DEV_NAME"
  t_kv "Model" "$DEV_NAME (vendor '$DMI_VENDOR', product '$DMI_PRODUCT', board '$DMI_BOARD', BIOS '$DMI_BIOS')" \
    "Bathysphere and the OXP3Deck plugin pick device-specific behaviour from these names. Serial numbers are never read."

  CPU_VENDOR=
  CPU_MODEL=
  CPU_COUNT=
  if [ -r "$R/proc/cpuinfo" ]; then
    _ci=$(awk -F': ' '$1 ~ /^vendor_id/ && v == "" { v = $2 } $1 ~ /^model name/ && m == "" { m = $2 }
      $1 ~ /^processor/ { n++ } END { if (v == "") v = "-"; if (m == "") m = "-"; print v; print m; print n + 0 }' "$R/proc/cpuinfo" 2>/dev/null)
    _ci_old=$IFS
    IFS=$NL
    set -f
    # shellcheck disable=SC2086 # three lines
    set -- $_ci
    set +f
    IFS=$_ci_old
    CPU_VENDOR=${1:-}
    CPU_MODEL=${2:-}
    CPU_COUNT=${3:-}
    [ "$CPU_VENDOR" != - ] || CPU_VENDOR=
    [ "$CPU_MODEL" != - ] || CPU_MODEL=
  fi
  j_open cpu
  j_strn vendor "$CPU_VENDOR"
  j_strn model "$CPU_MODEL"
  j_num threads "$CPU_COUNT"
  j_close
  t_kv "CPU" "${CPU_MODEL:-unknown} (${CPU_VENDOR:-unknown vendor}, ${CPU_COUNT:-?} threads)"

  j_aopen gpus
  for _gc in "$R"/sys/class/drm/card[0-9]*; do
    [ -d "$_gc" ] || continue
    case ${_gc##*/} in *-*) continue ;; esac
    rd "$_gc/device/vendor"
    _gv=$_v
    rd "$_gc/device/device"
    _gdev=$_v
    _gdrv=
    if [ -L "$_gc/device/driver" ]; then
      _gdrv=$(readlink -- "$_gc/device/driver" 2>/dev/null)
      _gdrv=${_gdrv##*/}
    fi
    case $_gv in
      0x1002) _gvn=AMD ;;
      0x8086) _gvn=Intel ;;
      0x10de) _gvn=NVIDIA ;;
      *) _gvn= ;;
    esac
    j_open ""
    j_str card "${_gc##*/}"
    j_strn vendorId "$_gv"
    j_strn vendor "$_gvn"
    j_strn deviceId "$_gdev"
    j_strn driver "$_gdrv"
    j_close
    t_kv "GPU ${_gc##*/}" "${_gvn:-vendor $_gv} device $_gdev, driver ${_gdrv:-unknown}"
  done
  j_aclose
  MEM_MIB=
  if [ -r "$R/proc/meminfo" ]; then
    _mk=$(awk '$1 == "MemTotal:" { print $2; exit }' "$R/proc/meminfo" 2>/dev/null)
    is_int "$_mk" && MEM_MIB=$((_mk / 1024))
  fi
  j_num memoryMiB "$MEM_MIB"
  t_kv "Memory" "${MEM_MIB:-?} MiB"
  j_close
}

probe_os() {
  t_head "Operating system"
  _osf="$R/etc/os-release"
  [ -f "$_osf" ] || _osf="$R/usr/lib/os-release"
  OS_ID='' OS_ID_LIKE='' OS_NAME='' OS_PRETTY='' OS_VERSION_ID='' OS_CODENAME='' OS_BUILD_ID=''
  OS_VARIANT_ID='' OS_VARIANT='' OS_IMAGE_ID='' OS_IMAGE_VERSION=''
  if [ -f "$_osf" ] && [ -r "$_osf" ]; then
    while IFS= read -r _ol || [ -n "$_ol" ]; do
      _ok=${_ol%%=*}
      _ov=${_ol#*=}
      case $_ov in
        \"*\") _ov=${_ov#\"} && _ov=${_ov%\"} ;;
        \'*\') _ov=${_ov#\'} && _ov=${_ov%\'} ;;
      esac
      case $_ok in
        ID) OS_ID=$_ov ;;
        ID_LIKE) OS_ID_LIKE=$_ov ;;
        NAME) OS_NAME=$_ov ;;
        PRETTY_NAME) OS_PRETTY=$_ov ;;
        VERSION_ID) OS_VERSION_ID=$_ov ;;
        VERSION_CODENAME) OS_CODENAME=$_ov ;;
        BUILD_ID) OS_BUILD_ID=$_ov ;;
        VARIANT_ID) OS_VARIANT_ID=$_ov ;;
        VARIANT) OS_VARIANT=$_ov ;;
        IMAGE_ID) OS_IMAGE_ID=$_ov ;;
        IMAGE_VERSION) OS_IMAGE_VERSION=$_ov ;;
      esac
    done <"$_osf"
  fi
  OS_HANDHELD=no
  OS_CHANNEL=
  OS_CHANNEL_SRC=
  case $OS_ID in
    steamos)
      OS_FAMILY=steamos
      OS_LABEL="SteamOS ${OS_VERSION_ID:-?} (variant ${OS_VARIANT_ID:-?}, build ${OS_BUILD_ID:-?})"
      # The OS update branch picked in Settings > System. Where SteamOS keeps it is UNVERIFIED;
      # /var/lib/steamos-branch is where steamos-select-branch is believed to write it.
      rd "$R/var/lib/steamos-branch"
      safe_token "$_v"
      if [ -n "$_t" ]; then
        OS_CHANNEL=$_t
        OS_CHANNEL_SRC=/var/lib/steamos-branch
      fi
      ;;
    cachyos)
      OS_FAMILY=cachyos
      if [ -d "$R/usr/share/cachyos-handheld" ] || pkgver cachyos-handheld; then OS_HANDHELD=yes; fi
      if [ "$OS_HANDHELD" = yes ]; then OS_LABEL="CachyOS Handheld Edition"; else OS_LABEL="CachyOS"; fi
      OS_CHANNEL=rolling
      OS_CHANNEL_SRC="CachyOS is a rolling release"
      ;;
    bazzite)
      OS_FAMILY=bazzite
      OS_LABEL="Bazzite ${OS_VERSION_ID:-?} (${OS_VARIANT_ID:-?})"
      _bt=
      if [ -r "$R/usr/share/ublue-os/image-info.json" ]; then
        _bt=$(sed -n 's/.*"image-tag"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$R/usr/share/ublue-os/image-info.json" 2>/dev/null | head -n 1)
      fi
      safe_token "$_bt"
      if [ -n "$_t" ]; then
        OS_CHANNEL=$_t
        OS_CHANNEL_SRC=/usr/share/ublue-os/image-info.json
      fi
      ;;
    *)
      OS_FAMILY=other
      OS_LABEL="${OS_PRETTY:-${OS_NAME:-unknown}}"
      ;;
  esac
  rd "$R/proc/sys/kernel/osrelease"
  KERNEL=$_v
  if [ -z "$KERNEL" ] && [ -z "$R" ]; then KERNEL=$(uname -r 2>/dev/null); fi
  _kmm=${KERNEL%%[!0-9.]*}
  KERNEL_MAJOR=${_kmm%%.*}
  _krest=${_kmm#*.}
  KERNEL_MINOR=${_krest%%.*}
  j_open os
  j_strn id "$OS_ID"
  j_strn idLike "$OS_ID_LIKE"
  j_strn name "$OS_NAME"
  j_strn versionId "$OS_VERSION_ID"
  j_strn versionCodename "$OS_CODENAME"
  j_strn buildId "$OS_BUILD_ID"
  j_strn variantId "$OS_VARIANT_ID"
  j_strn variant "$OS_VARIANT"
  j_strn imageId "$OS_IMAGE_ID"
  j_strn imageVersion "$OS_IMAGE_VERSION"
  j_str family "$OS_FAMILY"
  j_bool cachyosHandheld "$OS_HANDHELD"
  j_str label "$OS_LABEL"
  j_open channel
  j_strn value "$OS_CHANNEL"
  j_strn source "$OS_CHANNEL_SRC"
  j_close
  j_strn kernel "$KERNEL"
  if is_int "$KERNEL_MAJOR" && is_int "$KERNEL_MINOR"; then j_str kernelMajorMinor "$KERNEL_MAJOR.$KERNEL_MINOR"; else j_null kernelMajorMinor; fi
  j_close
  t_kv "System" "$OS_LABEL" "Bathysphere supports SteamOS, CachyOS Handheld and Bazzite; the version decides which Steam and gamescope behaviour to expect."
  t_kv "Update channel" "${OS_CHANNEL:-unknown}${OS_CHANNEL_SRC:+ (from $OS_CHANNEL_SRC)}" \
    "Stable, beta or preview. Beta systems get new Steam and gamescope versions first."
  t_kv "Kernel" "${KERNEL:-unknown}" "The kernel version decides which sandbox features exist (next section)."
}

LL_PY='import ctypes;l=ctypes.CDLL(None,use_errno=True);f=l.syscall;f.restype=ctypes.c_long;f.argtypes=[ctypes.c_long,ctypes.c_void_p,ctypes.c_size_t,ctypes.c_uint32];r=f(444,None,0,1);print("abi %d"%r if r>=0 else "errno %d"%ctypes.get_errno())'

probe_lsm() {
  t_head "Kernel security features (sandbox building blocks)"
  rd "$R/sys/kernel/security/lsm"
  LSM_LIST=$_v
  LL_IN_LSM=unknown
  if [ -n "$LSM_LIST" ]; then
    case ",$LSM_LIST," in *,landlock,*) LL_IN_LSM=yes ;; *) LL_IN_LSM=no ;; esac
  fi
  # Landlock ABI: landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION), syscall 444.
  LANDLOCK_ABI=
  LANDLOCK_STATUS=unknown
  LANDLOCK_METHOD=none
  if have python3; then
    LANDLOCK_METHOD=python3-ctypes
    _ll=$(run_t 8 python3 -I -B -c "$LL_PY" 2>/dev/null)
    case $_ll in
      "abi "*)
        LANDLOCK_ABI=${_ll#abi }
        if is_int "$LANDLOCK_ABI"; then LANDLOCK_STATUS=available; else LANDLOCK_ABI=; fi
        ;;
      "errno 38") LANDLOCK_STATUS=not-built ;;
      "errno 95") LANDLOCK_STATUS=disabled ;;
      "errno "*) LANDLOCK_STATUS=error ;;
    esac
  fi
  rd "$R/sys/module/apparmor/parameters/enabled"
  AA_ENABLED=$_v
  rd "$R/proc/sys/kernel/apparmor_restrict_unprivileged_userns"
  AA_RESTRICT=$_v
  SELINUX_PRESENT=no
  SELINUX_ENFORCE=
  if [ -e "$R/sys/fs/selinux/enforce" ]; then
    SELINUX_PRESENT=yes
    rd "$R/sys/fs/selinux/enforce"
    SELINUX_ENFORCE=$_v
  fi
  rd "$R/proc/sys/kernel/yama/ptrace_scope"
  YAMA=$_v
  # The "sandbox" object opened here is closed at the end of probe_cgroup (probes lsm, userns,
  # seccomp, bwrap and cgroup always run in that order).
  j_open sandbox
  j_open lsm
  j_strs active "$(printf '%s' "$LSM_LIST" | tr ',' '\n')"
  j_bool landlockInList "$LL_IN_LSM"
  j_close
  j_open landlock
  j_num abi "$LANDLOCK_ABI"
  j_str status "$LANDLOCK_STATUS"
  j_str method "$LANDLOCK_METHOD"
  j_close
  j_open apparmor
  case $AA_ENABLED in Y) j_bool enabled true ;; N) j_bool enabled false ;; *) j_null enabled ;; esac
  j_num restrictUnprivilegedUserns "$AA_RESTRICT"
  j_close
  j_open selinux
  j_bool present "$SELINUX_PRESENT"
  j_num enforce "$SELINUX_ENFORCE"
  j_close
  j_num yamaPtraceScope "$YAMA"
  t_kv "Active security modules" "${LSM_LIST:-unknown}" \
    "Bathysphere needs 'landlock' in this list to lock each plugin out of your files."
  case $LANDLOCK_STATUS in
    available) _llm="ABI $LANDLOCK_ABI" ;;
    not-built) _llm="not in this kernel" ;;
    disabled) _llm="built in but switched off at boot" ;;
    error) _llm="could not be asked ($_ll)" ;;
    *) _llm="unknown (python3 is not installed, so it was not asked)" ;;
  esac
  t_kv "Landlock" "$_llm" \
    "Any ABI of 1 or more works. Higher numbers add protections: 4 and up can also block network ports, 6 and up can block some local sockets and signals."
  t_kv "AppArmor" "enabled: ${AA_ENABLED:-not present}; restricts unprivileged user namespaces: ${AA_RESTRICT:-no setting}" \
    "If AppArmor blocks user namespaces, Bathysphere's outer sandbox (bubblewrap) cannot start and it falls back to reduced isolation."
  t_kv "SELinux" "present: $SELINUX_PRESENT${SELINUX_ENFORCE:+, enforcing: $SELINUX_ENFORCE}" "SELinux matters on Fedora-based systems such as Bazzite."
  t_kv "Yama ptrace scope" "${YAMA:-not present}" "1 or more means programs cannot inspect other programs, which helps keep plugins apart."
}

probe_userns() {
  t_head "User namespaces and sandbox test runs"
  rd "$R/proc/sys/user/max_user_namespaces"
  UNS_MAX=$_v
  rd "$R/proc/sys/kernel/unprivileged_userns_clone"
  UNS_CLONE=$_v
  UNS_UNSHARE=not-run
  UNS_UNSHARE_MSG=
  if have unshare; then
    _uo=$(run_t 8 unshare -Ur true 2>&1)
    _urc=$?
    if [ "$_urc" = 0 ]; then UNS_UNSHARE=ok; else
      UNS_UNSHARE=failed
      UNS_UNSHARE_MSG=$(printf '%s' "$_uo" | head -n 1 | cut -c1-120)
    fi
  fi
  UNS_BWRAP=not-run
  UNS_BWRAP_MSG=
  UNS_BWRAP_ALL=not-run
  UNS_BWRAP_ALL_MSG=
  if have bwrap; then
    _uo=$(run_t 8 bwrap --unshare-user --ro-bind / / true 2>&1)
    _urc=$?
    if [ "$_urc" = 0 ]; then UNS_BWRAP=ok; else
      UNS_BWRAP=failed
      UNS_BWRAP_MSG=$(printf '%s' "$_uo" | head -n 1 | cut -c1-120)
    fi
    _uo=$(run_t 8 bwrap --unshare-all --die-with-parent --ro-bind / / --proc /proc --dev /dev true 2>&1)
    _urc=$?
    if [ "$_urc" = 0 ]; then UNS_BWRAP_ALL=ok; else
      UNS_BWRAP_ALL=failed
      UNS_BWRAP_ALL_MSG=$(printf '%s' "$_uo" | head -n 1 | cut -c1-120)
    fi
  fi
  j_open userns
  j_num maxUserNamespaces "$UNS_MAX"
  j_num unprivilegedUsernsClone "$UNS_CLONE"
  j_open unshareTest
  j_str command "unshare -Ur true"
  j_str result "$UNS_UNSHARE"
  j_strn message "$UNS_UNSHARE_MSG"
  j_close
  j_open bwrapTest
  j_str command "bwrap --unshare-user --ro-bind / / true"
  j_str result "$UNS_BWRAP"
  j_strn message "$UNS_BWRAP_MSG"
  j_close
  j_open bwrapAllTest
  j_str command "bwrap --unshare-all --die-with-parent --ro-bind / / --proc /proc --dev /dev true"
  j_str result "$UNS_BWRAP_ALL"
  j_strn message "$UNS_BWRAP_ALL_MSG"
  j_close
  j_close
  t_kv "Kernel settings" "max_user_namespaces=${UNS_MAX:-?}, unprivileged_userns_clone=${UNS_CLONE:-not present}" \
    "A normal user may create sandboxes when the first number is above 0 and the second is 1 or not present."
  t_kv "Test: unshare -Ur true" "$UNS_UNSHARE${UNS_UNSHARE_MSG:+ ($UNS_UNSHARE_MSG)}" \
    "Runs the do-nothing program 'true' in a new user namespace. 'ok' means your user can create one."
  t_kv "Test: bwrap (user namespace)" "$UNS_BWRAP${UNS_BWRAP_MSG:+ ($UNS_BWRAP_MSG)}" \
    "The same through bubblewrap, the sandbox tool Bathysphere uses."
  t_kv "Test: bwrap (all namespaces)" "$UNS_BWRAP_ALL${UNS_BWRAP_ALL_MSG:+ ($UNS_BWRAP_ALL_MSG)}" \
    "Close to the real plugin sandbox: no network, own process list. 'ok' means full isolation can work here."
}

probe_seccomp() {
  SECCOMP_FIELD=
  SECCOMP_FILTERS=
  NNP=
  if [ -r "$R/proc/self/status" ]; then
    while IFS= read -r _sl || [ -n "$_sl" ]; do
      _sk=${_sl%%:*}
      _sv=${_sl#*:}
      _sv=${_sv#"${_sv%%[!"$WS"]*}"}
      case $_sk in
        Seccomp) SECCOMP_FIELD=$_sv ;;
        Seccomp_filters) SECCOMP_FILTERS=$_sv ;;
        NoNewPrivs) NNP=$_sv ;;
      esac
    done <"$R/proc/self/status"
  fi
  rd "$R/proc/sys/kernel/seccomp/actions_avail"
  SECCOMP_ACTIONS=$_v
  if [ -n "$SECCOMP_ACTIONS" ] || [ -n "$SECCOMP_FILTERS" ]; then
    SECCOMP_OK=yes
  elif [ -n "$SECCOMP_FIELD" ]; then
    SECCOMP_OK=unknown
  else
    SECCOMP_OK=unknown
  fi
  j_open seccomp
  j_bool available "$SECCOMP_OK"
  j_num modeOfThisShell "$SECCOMP_FIELD"
  j_strs actionsAvailable "$(printf '%s' "$SECCOMP_ACTIONS" | tr ' ' '\n')"
  j_num noNewPrivs "$NNP"
  j_close
  t_kv "Seccomp" "available: $SECCOMP_OK${SECCOMP_ACTIONS:+ (actions: $SECCOMP_ACTIONS)}" \
    "Seccomp limits which system calls a plugin may make. Every current kernel has it."
}

probe_bwrap() {
  BWRAP_PATH=
  BWRAP_VERSION=
  BWRAP_SETUID=unknown
  BWRAP_MODE=
  if have bwrap; then
    BWRAP_PATH=$(command -v bwrap)
    if perm "$BWRAP_PATH"; then
      BWRAP_MODE=$_mode
      case $_mode in [4-7]???) BWRAP_SETUID=yes ;; *) BWRAP_SETUID=no ;; esac
    fi
    BWRAP_VERSION=$(run_t 5 bwrap --version 2>/dev/null | head -n 1)
  fi
  pkgver bubblewrap
  j_open bubblewrap
  j_test present [ -n "$BWRAP_PATH" ]
  j_strn path "$BWRAP_PATH"
  j_strn version "$BWRAP_VERSION"
  j_strn mode "$BWRAP_MODE"
  j_bool setuid "$BWRAP_SETUID"
  j_strn packageVersion "$_pv"
  j_close
  t_kv "bubblewrap version" "${BWRAP_PATH:-not installed}${BWRAP_VERSION:+, $BWRAP_VERSION}${BWRAP_MODE:+, mode $BWRAP_MODE}, setuid: $BWRAP_SETUID" \
    "Bathysphere wraps each plugin in bubblewrap. It should not be setuid; it works through user namespaces."
}

probe_cgroup() {
  CG_V2=no
  [ -f "$R/sys/fs/cgroup/cgroup.controllers" ] && CG_V2=yes
  rd "$R/sys/fs/cgroup/user.slice/user-$ME_UID.slice/user@$ME_UID.service/cgroup.controllers"
  CG_USER=$_v
  j_open cgroup
  j_bool v2 "$CG_V2"
  j_strs userManagerControllers "$(printf '%s' "$CG_USER" | tr ' ' '\n')"
  j_close
  j_close
  t_kv "cgroup controllers for your user manager" "${CG_USER:-unknown}" \
    "Bathysphere caps each plugin's memory and CPU with these. It needs 'memory', 'cpu' and 'pids'."
}

probe_systemd() {
  t_head "Session services (systemd)"
  SYSTEMD_USER_STATE=no-systemctl
  if have systemctl; then
    SYSTEMD_USER_STATE=$(run_t 5 systemctl --user is-system-running 2>/dev/null | head -n 1)
    safe_token "$SYSTEMD_USER_STATE"
    SYSTEMD_USER_STATE=${_t:-unavailable}
  fi
  RT_SET=no
  RT_EXISTS=no
  if [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    RT_SET=yes
    [ -d "$RT" ] && RT_EXISTS=yes
  fi
  UNITS=
  _sd_user="graphical-session.target gamescope-session.target gamescope-session.service steam-launcher.service steamos-manager.service steamos-powerbuttond.service gamescope-mangoapp.service plugin_loader.service bathysphere-hostd.service"
  _sd_sys="steamos-manager.service inputplumber.service powerstation.service power-profiles-daemon.service tuned-ppd.service tuned.service hhd.service plugin_loader.service"
  # shellcheck disable=SC2086 # unit name lists
  _sd_o=$(units_show user $_sd_user)
  _sd_old=$IFS
  IFS=$NL
  set -f
  for _sd_l in $_sd_o; do UNITS="${UNITS}user$US$_sd_l$NL"; done
  set +f
  IFS=$_sd_old
  # shellcheck disable=SC2086 # unit name lists
  _sd_o=$(units_show system $_sd_sys)
  IFS=$NL
  set -f
  for _sd_l in $_sd_o; do UNITS="${UNITS}system$US$_sd_l$NL"; done
  set +f
  IFS=$_sd_old
  # hhd runs as a template unit named after the user (hhd@<user>.service).
  HHD_UNITS=
  if have systemctl; then
    _sd_o=$(run_t 5 systemctl --system --no-pager list-units --all --plain --no-legend 'hhd@*' 2>/dev/null)
    IFS=$NL
    set -f
    for _sd_l in $_sd_o; do
      IFS=$_sd_old
      # shellcheck disable=SC2086 # columns: unit load active sub description
      set -- $_sd_l
      _sd_u=${1:-}
      case $_sd_u in hhd@*.service) ;; *) continue ;; esac
      _sd_i=${_sd_u#hhd@}
      _sd_i=${_sd_i%.service}
      if [ "$_sd_i" = "$U_NAME" ]; then _sd_u="hhd@<user>.service"; else _sd_u="hhd@<other>.service"; fi
      UNITS="${UNITS}system$US$_sd_u$US${2:-}$US${3:-}$US${4:-}$US$NL"
      ladd HHD_UNITS "$_sd_u ${3:-}"
      IFS=$NL
    done
    set +f
    IFS=$_sd_old
  fi
  j_open systemd
  j_str userManager "$SYSTEMD_USER_STATE"
  j_bool xdgRuntimeDirSet "$RT_SET"
  j_bool xdgRuntimeDirExists "$RT_EXISTS"
  j_bool sessionBus "$SESSION_BUS"
  j_aopen units
  IFS=$NL
  set -f
  for _sd_l in $UNITS; do
    IFS=$US
    # shellcheck disable=SC2086 # fields separated by \037
    set -- $_sd_l
    IFS=$_sd_old
    j_open ""
    j_str scope "${1:-}"
    j_str unit "${2:-}"
    j_strn load "${3:-}"
    j_strn active "${4:-}"
    j_strn sub "${5:-}"
    j_strn unitFileState "${6:-}"
    j_close
    IFS=$NL
  done
  set +f
  IFS=$_sd_old
  j_aclose
  j_close
  t_kv "systemd --user in this session" "$SYSTEMD_USER_STATE" \
    "Bathysphere's background program runs as a systemd user service. 'running' (or 'degraded', which only means some other service failed) is what it needs."
  t_kv "XDG_RUNTIME_DIR" "set: $RT_SET, exists: $RT_EXISTS" "Your private runtime folder; Bathysphere keeps its socket there."
  t_kv "Session message bus" "$SESSION_BUS" "Needed to talk to SteamOS Manager."
  IFS=$NL
  set -f
  for _sd_l in $UNITS; do
    IFS=$US
    # shellcheck disable=SC2086 # fields separated by \037
    set -- $_sd_l
    IFS=$_sd_old
    case ${3:-} in not-found | '') ;; *) t_note "${1:-} unit ${2:-}: ${4:-?} (${5:-?}), unit file ${6:-?}" ;; esac
    IFS=$NL
  done
  set +f
  IFS=$_sd_old
}

PS_GAMESCOPE=0 PS_STEAM=0 PS_WEBHELPER=0 PS_PLASMA=0 PS_KWIN=0 PS_GNOME=0 PS_MANGOAPP=0
PS_DECKY=0 PS_HHD=0 PS_INPUTPLUMBER=0 PS_SOM=0 PS_POWERSTATION=0
WEBHELPER_PIDS=
STEAM_START_TICKS=
scan_processes() {
  for _pp_d in "$R"/proc/[0-9]*; do
    rd_full "$_pp_d/comm"
    case $_v in
      gamescope | gamescope-wl) PS_GAMESCOPE=$((PS_GAMESCOPE + 1)) ;;
      steam)
        PS_STEAM=$((PS_STEAM + 1))
        rd_full "$_pp_d/stat"
        _pp_st=${_v##*) }
        set -f
        # shellcheck disable=SC2086 # /proc/<pid>/stat fields
        set -- $_pp_st
        set +f
        if [ $# -ge 20 ] && is_int "${20}"; then
          if [ -z "$STEAM_START_TICKS" ] || [ "${20}" -lt "$STEAM_START_TICKS" ]; then STEAM_START_TICKS=${20}; fi
        fi
        ;;
      steamwebhelper)
        PS_WEBHELPER=$((PS_WEBHELPER + 1))
        ladd WEBHELPER_PIDS "${_pp_d##*/}"
        ;;
      plasmashell) PS_PLASMA=$((PS_PLASMA + 1)) ;;
      kwin_wayland | kwin_x11) PS_KWIN=$((PS_KWIN + 1)) ;;
      gnome-shell) PS_GNOME=$((PS_GNOME + 1)) ;;
      mangoapp) PS_MANGOAPP=$((PS_MANGOAPP + 1)) ;;
      PluginLoader) PS_DECKY=$((PS_DECKY + 1)) ;;
      hhd) PS_HHD=$((PS_HHD + 1)) ;;
      inputplumber) PS_INPUTPLUMBER=$((PS_INPUTPLUMBER + 1)) ;;
      steamos-manager) PS_SOM=$((PS_SOM + 1)) ;;
      powerstation) PS_POWERSTATION=$((PS_POWERSTATION + 1)) ;;
    esac
  done
  STEAM_UPTIME=
  if [ -n "$STEAM_START_TICKS" ]; then
    _pp_hz=$(getconf CLK_TCK 2>/dev/null)
    is_int "$_pp_hz" && [ "$_pp_hz" -gt 0 ] || _pp_hz=100
    rd_full "$R/proc/uptime"
    _pp_up=${_v%%[. ]*}
    if is_int "$_pp_up"; then STEAM_UPTIME=$((_pp_up - STEAM_START_TICKS / _pp_hz)); fi
  fi
}

probe_session() {
  t_head "Game Mode or Desktop Mode"
  scan_processes
  GS_ENV_FILE=
  [ -n "$RT" ] && GS_ENV_FILE="$RT/gamescope-environment"
  GS_TARGET_ACTIVE=no
  unit_state user gamescope-session.target
  [ "$_ua" = active ] && GS_TARGET_ACTIVE=yes
  MODE_EVIDENCE=
  [ "$GS_TARGET_ACTIVE" = yes ] && ladd MODE_EVIDENCE "gamescope-session.target is active"
  [ "$PS_GAMESCOPE" -gt 0 ] && ladd MODE_EVIDENCE "$PS_GAMESCOPE gamescope process(es) running"
  [ "$PS_PLASMA" -gt 0 ] && ladd MODE_EVIDENCE "plasmashell (KDE desktop) running"
  [ "$PS_KWIN" -gt 0 ] && ladd MODE_EVIDENCE "kwin (KDE window manager) running"
  [ "$PS_GNOME" -gt 0 ] && ladd MODE_EVIDENCE "gnome-shell running"
  if [ "$GS_TARGET_ACTIVE" = yes ] || { [ "$PS_GAMESCOPE" -gt 0 ] && [ "$PS_PLASMA" -eq 0 ] && [ "$PS_KWIN" -eq 0 ] && [ "$PS_GNOME" -eq 0 ]; }; then
    MODE=game
  elif [ "$PS_PLASMA" -gt 0 ] || [ "$PS_KWIN" -gt 0 ] || [ "$PS_GNOME" -gt 0 ]; then
    MODE=desktop
  else
    MODE=unknown
  fi
  OVER_SSH=no
  [ -n "${SSH_CONNECTION:-}${SSH_TTY:-}" ] && OVER_SSH=yes
  j_open session
  j_str mode "$MODE"
  j_strs evidence "$MODE_EVIDENCE"
  safe_token "${XDG_CURRENT_DESKTOP:-}"
  j_strn xdgCurrentDesktop "$_t"
  safe_token "${XDG_SESSION_TYPE:-}"
  j_strn xdgSessionType "$_t"
  safe_token "${DESKTOP_SESSION:-}"
  j_strn desktopSession "$_t"
  j_bool overSsh "$OVER_SSH"
  j_open processes
  j_num gamescope "$PS_GAMESCOPE"
  j_num steam "$PS_STEAM"
  j_num steamwebhelper "$PS_WEBHELPER"
  j_num plasmashell "$PS_PLASMA"
  j_num kwin "$PS_KWIN"
  j_num gnomeShell "$PS_GNOME"
  j_num mangoapp "$PS_MANGOAPP"
  j_num deckyPluginLoader "$PS_DECKY"
  j_num hhd "$PS_HHD"
  j_num inputplumber "$PS_INPUTPLUMBER"
  j_num steamosManager "$PS_SOM"
  j_num powerstation "$PS_POWERSTATION"
  j_close
  j_close
  case $MODE in
    game) _mm="Game Mode is running." ;;
    desktop) _mm="Desktop Mode. Some answers (SteamOS Manager, gamescope) are only complete in Game Mode; that is expected." ;;
    *) _mm="Could not tell." ;;
  esac
  t_kv "Mode" "$MODE" "$_mm"
}

probe_gamescope() {
  t_head "gamescope (the Game Mode compositor)"
  GS_BIN="$R/usr/bin/gamescope"
  GS_PRESENT=no
  GS_VERSION=
  GS_VERSION_SRC=none
  pkgver gamescope
  GS_PKG=$_pv
  if [ -f "$GS_BIN" ]; then GS_PRESENT=yes; fi
  if [ -n "$GS_PKG" ]; then
    GS_VERSION=${GS_PKG%-*}
    GS_VERSION_SRC=package
  elif [ "$GS_PRESENT" = yes ] && [ -r "$GS_BIN" ]; then
    # gamescope's own version string is "<git describe> (<compiler> <version>)"; it is read
    # from the binary because running `gamescope --version` on an old build could start it.
    _gs_s=$(run_t 10 grep -a -o -m 1 -E '[0-9]+\.[0-9]+\.[0-9]+(\.[0-9]+)?[^ ()"]* \((gcc|clang|GCC|Clang) [0-9][0-9.]*\)' "$GS_BIN" 2>/dev/null | head -n 1)
    if [ -n "$_gs_s" ]; then
      GS_VERSION=${_gs_s%% *}
      GS_VERSION_SRC=binary-strings
    fi
  fi
  # $XDG_RUNTIME_DIR/gamescope-environment is an `env` dump written by the session script.
  # Only the keys below are taken from it.
  GS_ENV_EXISTS=no
  GS_ENV_AGE=
  GS_WL=
  GS_WL_LIVE=unknown
  GS_X=
  GS_X_LIVE=unknown
  if [ -n "$GS_ENV_FILE" ] && [ -f "$GS_ENV_FILE" ]; then
    GS_ENV_EXISTS=yes
    age "$GS_ENV_FILE"
    GS_ENV_AGE=$_age
  fi
  j_open gamescope
  j_bool installed "$GS_PRESENT"
  j_strn version "$GS_VERSION"
  j_str versionSource "$GS_VERSION_SRC"
  j_strn packageVersion "$GS_PKG"
  j_open environmentFile
  j_bool exists "$GS_ENV_EXISTS"
  j_num ageSeconds "$GS_ENV_AGE"
  j_open keys
  if [ "$GS_ENV_EXISTS" = yes ] && small "$GS_ENV_FILE" 262144; then
    while IFS= read -r _ge_l || [ -n "$_ge_l" ]; do
      _ge_k=${_ge_l%%=*}
      _ge_v=${_ge_l#*=}
      case $_ge_k in
        DISPLAY | GAMESCOPE_WAYLAND_DISPLAY | XDG_SESSION_TYPE | XDG_CURRENT_DESKTOP | ENABLE_GAMESCOPE_WSI | \
          STEAM_MULTIPLE_XWAYLANDS | STEAM_LAUNCH_WRAPPER_SCOPE | STEAM_USE_MANGOAPP | STEAM_GAMESCOPE_HDR_SUPPORTED | \
          STEAM_GAMESCOPE_VRR_SUPPORTED | STEAM_GAMESCOPE_DYNAMIC_FPSLIMITER | STEAM_ENABLE_FAN_CONTROL | \
          STEAM_GAMESCOPE_COLOR_MANAGED | STEAM_DISABLE_MANGOAPP_ATOM_WORKAROUND | GAMESCOPE_DISPLAY_DISABLED)
          safe_token "$_ge_v"
          j_strn "$_ge_k" "$_t"
          case $_ge_k in
            GAMESCOPE_WAYLAND_DISPLAY) GS_WL=$_t ;;
            DISPLAY) GS_X=$_t ;;
          esac
          ;;
      esac
    done <"$GS_ENV_FILE"
  fi
  j_close
  case $GS_WL in
    gamescope-[0-9]*) if [ -S "$RT/$GS_WL" ]; then GS_WL_LIVE=yes; else GS_WL_LIVE=no; fi ;;
  esac
  case $GS_X in
    :[0-9]*)
      _gx=${GS_X#:}
      _gx=${_gx%%.*}
      if [ -S "$R/tmp/.X11-unix/X$_gx" ]; then GS_X_LIVE=yes; else GS_X_LIVE=no; fi
      ;;
  esac
  j_bool waylandSocketLive "$GS_WL_LIVE"
  j_bool xSocketLive "$GS_X_LIVE"
  j_close
  j_open luaScripts
  for _gl in /usr/share/gamescope/scripts /etc/gamescope/scripts "$HOME/.config/gamescope/scripts"; do
    case $_gl in "$HOME"/*) _gl_r="$H${_gl#"$HOME"}" ;; *) _gl_r="$R$_gl" ;; esac
    _gl_n=0
    _gl_e=no
    if [ -d "$_gl_r" ]; then
      _gl_e=yes
      for _gl_f in "$_gl_r"/* "$_gl_r"/*/*; do [ -e "$_gl_f" ] && _gl_n=$((_gl_n + 1)); done
    fi
    case $_gl in
      /usr/*) _gl_key=usrShare ;;
      /etc/*) _gl_key=etc ;;
      *) _gl_key=userConfig ;;
    esac
    j_open "$_gl_key"
    j_bool exists "$_gl_e"
    j_num entries "$_gl_n"
    j_close
  done
  j_close
  j_close
  t_kv "gamescope version" "${GS_VERSION:-not found}${GS_VERSION_SRC:+ (from $GS_VERSION_SRC)}" \
    "The version decides how Bathysphere's overlay must size itself and which control features it can use."
  t_kv "Session environment file" "exists: $GS_ENV_EXISTS${GS_ENV_AGE:+, written ${GS_ENV_AGE}s ago}; Wayland display ${GS_WL:-?} live: $GS_WL_LIVE; X display ${GS_X:-?} live: $GS_X_LIVE" \
    "Game Mode writes this file when it starts. In Desktop Mode an old copy may remain on SteamOS, which is why the sockets are checked too."
}

probe_steamos_manager() {
  t_head "SteamOS Manager (hardware controls Steam uses)"
  SOM_NAME=com.steampowered.SteamOSManager1
  SOM_PATH=/com/steampowered/SteamOSManager1
  SOM_BIN=no
  { [ -e "$R/usr/bin/steamos-manager" ] || [ -e "$R/usr/lib/steamos-manager" ]; } && SOM_BIN=yes
  pkgver steamos-manager
  SOM_PKG=$_pv
  SOM_UNIT_USER=no
  SOM_UNIT_SYS=no
  [ -f "$R/usr/lib/systemd/user/steamos-manager.service" ] && SOM_UNIT_USER=yes
  [ -f "$R/usr/lib/systemd/system/steamos-manager.service" ] && SOM_UNIT_SYS=yes
  SOM_ACT_USER=no
  SOM_ACT_SYS=no
  [ -f "$R/usr/share/dbus-1/services/$SOM_NAME.service" ] && SOM_ACT_USER=yes
  [ -f "$R/usr/share/dbus-1/system-services/$SOM_NAME.service" ] && SOM_ACT_SYS=yes
  bus_owned user "$SOM_NAME"
  SOM_OWNED=$_owned
  SOM_TOOL=$_btool
  bus_owned system "$SOM_NAME"
  SOM_SYS_OWNED=$_owned
  SOM_IFACES=
  SOM_HAS_TDP=no
  true >"$WORK"
  if [ "$SOM_OWNED" = yes ]; then
    # Introspection reads interface, method and property names, and property values (the
    # same Properties.GetAll a settings page does). Nothing is called or set, and no password
    # dialog may be shown for it.
    if [ "$SOM_TOOL" = busctl ]; then
      run_t 8 busctl --user --no-pager --auto-start=no --allow-interactive-authorization=no introspect "$SOM_NAME" "$SOM_PATH" 2>/dev/null |
        awk -v us="$US" "$AWK_BUSCTL" >"$WORK" 2>/dev/null
    elif [ "$SOM_TOOL" = gdbus ]; then
      run_t 8 gdbus introspect --session --dest "$SOM_NAME" --object-path "$SOM_PATH" 2>/dev/null |
        awk -v us="$US" "$AWK_GDBUS" >"$WORK" 2>/dev/null
    fi
  fi
  j_open steamosManager
  j_bool binary "$SOM_BIN"
  j_strn packageVersion "$SOM_PKG"
  j_bool userUnitFile "$SOM_UNIT_USER"
  j_bool systemUnitFile "$SOM_UNIT_SYS"
  unit_state user steamos-manager.service
  j_strn userUnitActive "$_ua"
  unit_state system steamos-manager.service
  j_strn systemUnitActive "$_ua"
  j_bool sessionBusActivatable "$SOM_ACT_USER"
  j_bool systemBusActivatable "$SOM_ACT_SYS"
  j_str sessionBusOwned "$SOM_OWNED"
  j_str systemBusOwned "$SOM_SYS_OWNED"
  j_str busTool "$SOM_TOOL"
  j_aopen interfaces
  _so_open=0
  _so_m=
  _so_old=$IFS
  while IFS= read -r _so_l || [ -n "$_so_l" ]; do
    _so_k=${_so_l%%"$US"*}
    _so_r=${_so_l#*"$US"}
    case $_so_k in
      I)
        if [ "$_so_open" = 1 ]; then
          j_aclose
          j_strs methods "$_so_m"
          j_close
        fi
        j_open ""
        j_str name "$_so_r"
        j_aopen properties
        _so_open=1
        _so_m=
        _so_short=${_so_r#com.steampowered.SteamOSManager1.}
        ladd SOM_IFACES "$_so_short"
        [ "$_so_short" = TdpLimit1 ] && SOM_HAS_TDP=yes
        ;;
      P)
        [ "$_so_open" = 1 ] || continue
        IFS=$US
        set -f
        # shellcheck disable=SC2086 # fields separated by \037
        set -- $_so_r
        set +f
        IFS=$_so_old
        _so_val=${3:-}
        [ "${#_so_val}" -le 160 ] || _so_val="(long value, ${#_so_val} characters, not recorded)"
        j_open ""
        j_str name "${1:-}"
        j_strn signature "${2:-}"
        j_str value "$_so_val"
        j_strn flags "${4:-}"
        j_close
        ladd SOM_PROPS_TXT "${_so_short}.${1:-} = $_so_val"
        ;;
      M) [ "$_so_open" = 1 ] && ladd _so_m "$_so_r" ;;
    esac
  done <"$WORK"
  IFS=$_so_old
  if [ "$_so_open" = 1 ]; then
    j_aclose
    j_strs methods "$_so_m"
    j_close
  fi
  j_aclose
  # Device profiles and remotes (other packages that serve an interface through SteamOS Manager).
  _so_dev=
  for _so_f in "$R"/usr/share/steamos-manager/devices/*.toml; do [ -f "$_so_f" ] && ladd _so_dev "${_so_f##*/}"; done
  j_strs deviceProfiles "$_so_dev"
  j_test platformToml [ -f "$R/usr/share/steamos-manager/platform.toml" ]
  SOM_REMOTES=
  # SteamOS Manager loads only *.toml files, whose section names are interface names. Decky's
  # OXP3Deck pauses its TDP control when any file in these folders contains "TdpLimit1"
  # (oxp3deck power.py _steamos_remote), so every file is looked at for that (re-plan B10).
  SOM_REMOTE_TDP=no
  j_aopen remotes
  for _so_f in "$R"/usr/share/steamos-manager/remotes.d/* "$R"/etc/steamos-manager/remotes.d/*; do
    [ -f "$_so_f" ] || continue
    lp "$_so_f"
    _so_sec=
    _so_tdp=unknown
    if small "$_so_f" 1000000; then
      _so_sec=$(run_t 5 sed -n 's/^[[:space:]]*\[\([A-Za-z0-9_.]*\)\][[:space:]]*$/\1/p' "$_so_f" 2>/dev/null | head -n 32)
      if run_t 5 grep -q -F TdpLimit1 "$_so_f" 2>/dev/null; then _so_tdp=yes; else _so_tdp=no; fi
    fi
    case ${_so_f##*/} in *.toml) _so_load=yes ;; *) _so_load=no ;; esac
    [ "$_so_tdp" = yes ] && SOM_REMOTE_TDP=yes
    j_open ""
    j_str file "$_lp"
    j_strs interfaces "$_so_sec"
    j_bool loadedBySteamosManager "$_so_load"
    j_bool mentionsTdpLimit1 "$_so_tdp"
    j_close
    ladd SOM_REMOTES "$_lp: $(printf '%s' "$_so_sec" | tr '\n' ' ')$([ "$_so_load" = no ] && printf '(not loaded: not a .toml file)')"
  done
  j_aclose
  j_close
  SOM_IFACE_COUNT=0
  _so_old=$IFS
  IFS=$NL
  set -f
  for _so_i in $SOM_IFACES; do SOM_IFACE_COUNT=$((SOM_IFACE_COUNT + 1)); done
  set +f
  IFS=$_so_old
  t_kv "Installed (package version)" "binary: $SOM_BIN${SOM_PKG:+, package $SOM_PKG}; user unit: $SOM_UNIT_USER, system unit: $SOM_UNIT_SYS" \
    "SteamOS Manager is Valve's service behind Steam's TDP, GPU clock and charge-limit sliders. Bathysphere changes hardware only through it."
  t_kv "Running in this session" "$SOM_OWNED (asked with $SOM_TOOL)" \
    "Its interfaces can only be listed while it runs. In Desktop Mode it may not be running; that is fine."
  if [ "$SOM_IFACE_COUNT" -gt 0 ]; then
    t_kv "Interfaces" "$(printf '%s' "$SOM_IFACES" | tr '\n' ' ')" \
      "TdpLimit1 means Steam's TDP slider works on this device; GpuPerformanceLevel1, BatteryChargeLimit1 and PerformanceProfile1 are the other sliders."
    _so_old=$IFS
    IFS=$NL
    set -f
    for _so_i in $SOM_PROPS_TXT; do t_note "$_so_i"; done
    set +f
    IFS=$_so_old
  fi
  t_kv "Device profiles shipped" "$(printf '%s' "$_so_dev" | wc -l | tr -d ' ') file(s)"
  t_kv "Remote providers" "$(printf '%s' "${SOM_REMOTES:-none}" | tr '\n' ';' | sed 's/;$//; s/;/; /g')" \
    "A remote is a separate system package that serves, for example, TdpLimit1 for a device SteamOS Manager does not know. Decky's OXP3Deck pauses its own TDP control when one exists."
}

probe_services() {
  t_head "Input and power services"
  j_open services
  for _sv in inputplumber hhd powerstation power-profiles-daemon tuned-ppd steamos-powerbuttond; do
    _sv_bus=
    _sv_unit=
    _sv_scope=system
    _sv_bin=
    _sv_proc=
    case $_sv in
      inputplumber)
        _sv_key=inputplumber
        _sv_bus=org.shadowblip.InputPlumber
        _sv_unit=inputplumber.service
        _sv_bin=/usr/bin/inputplumber
        _sv_proc=$PS_INPUTPLUMBER
        ;;
      hhd)
        _sv_key=handheldDaemon
        _sv_unit=hhd.service
        _sv_bin=/usr/bin/hhd
        _sv_proc=$PS_HHD
        ;;
      powerstation)
        _sv_key=powerstation
        _sv_bus=org.shadowblip.PowerStation
        _sv_unit=powerstation.service
        _sv_bin=/usr/bin/powerstation
        _sv_proc=$PS_POWERSTATION
        ;;
      power-profiles-daemon)
        _sv_key=powerProfilesDaemon
        _sv_bus=org.freedesktop.UPower.PowerProfiles
        _sv_unit=power-profiles-daemon.service
        _sv_bin=/usr/lib/power-profiles-daemon
        ;;
      tuned-ppd)
        _sv_key=tunedPpd
        _sv_unit=tuned-ppd.service
        _sv_bin=/usr/bin/tuned-ppd
        ;;
      steamos-powerbuttond)
        _sv_key=steamosPowerbuttond
        _sv_unit=steamos-powerbuttond.service
        _sv_scope=user
        _sv_bin=/usr/lib/steamos-powerbuttond
        ;;
    esac
    pkgver "$_sv"
    _sv_pv=$_pv
    unit_state "$_sv_scope" "$_sv_unit"
    j_open "$_sv_key"
    j_strn packageVersion "$_sv_pv"
    _sv_b=no
    [ -e "$R$_sv_bin" ] && _sv_b=yes
    [ "$_sv" = power-profiles-daemon ] && [ -e "$R/usr/libexec/power-profiles-daemon" ] && _sv_b=yes
    j_bool binary "$_sv_b"
    j_str unit "$_sv_unit"
    j_strn unitLoad "$_ul"
    j_strn unitActive "$_ua"
    j_strn unitFileState "$_uf"
    _sv_line="package version ${_sv_pv:-not installed}, $_sv_unit ${_ua:-unknown}"
    _sv_owned=
    if [ -n "$_sv_bus" ]; then
      bus_owned system "$_sv_bus"
      _sv_owned=$_owned
      j_str busName "$_sv_bus"
      j_str busOwned "$_sv_owned"
      _sv_line="$_sv_line, bus name ${_sv_owned}"
    fi
    if [ -n "$_sv_proc" ]; then j_num processes "$_sv_proc"; fi
    if [ "$_sv" = hhd ]; then
      j_strs instanceUnits "$HHD_UNITS"
      [ -n "$HHD_UNITS" ] && _sv_line="$_sv_line, $(printf '%s' "$HHD_UNITS" | tr '\n' ' ')"
    fi
    if [ "$_sv" = power-profiles-daemon ]; then
      _sv_prof=
      if [ "$_sv_owned" != yes ]; then
        bus_owned system net.hadess.PowerProfiles
        [ "$_owned" = yes ] && _sv_owned=yes && _sv_bus=net.hadess.PowerProfiles
      fi
      if [ "$_sv_owned" = yes ]; then
        _sv_path=/$(printf '%s' "$_sv_bus" | tr '.' '/')
        if [ "$_btool" = busctl ]; then
          _sv_prof=$(run_t 5 busctl --system --auto-start=no --allow-interactive-authorization=no get-property "$_sv_bus" "$_sv_path" "$_sv_bus" ActiveProfile 2>/dev/null)
          _sv_prof=${_sv_prof#s \"}
          _sv_prof=${_sv_prof%\"}
        elif [ "$_btool" = gdbus ]; then
          _sv_prof=$(run_t 5 gdbus call --system --dest "$_sv_bus" --object-path "$_sv_path" --method org.freedesktop.DBus.Properties.Get "$_sv_bus" ActiveProfile 2>/dev/null |
            sed -n "s/^(<'\([^']*\)'>,)\$/\1/p")
        fi
      fi
      safe_token "$_sv_prof"
      j_strn activeProfile "$_t"
      [ -n "$_t" ] && _sv_line="$_sv_line, active profile $_t"
    fi
    j_close
    case $_sv in
      inputplumber) _sv_m="InputPlumber turns a handheld's buttons into a standard controller. On an ONEXPLAYER it may let Bathysphere's overlay take the D-pad." ;;
      hhd) _sv_m="Handheld Daemon is another controller and power service (common on Bazzite)." ;;
      powerstation) _sv_m="PowerStation is a power-control service used by some systems." ;;
      power-profiles-daemon) _sv_m="The desktop power modes (power saver, balanced, performance)." ;;
      tuned-ppd) _sv_m="Bazzite's replacement for power-profiles-daemon." ;;
      steamos-powerbuttond) _sv_m="Handles the power button in Game Mode." ;;
    esac
    t_kv "$_sv" "$_sv_line" "$_sv_m"
  done
  j_close
  # Versions of other packages that matter for Bathysphere.
  j_aopen packages
  for _pk in gamescope steamos-manager inputplumber hhd powerstation power-profiles-daemon tuned-ppd bubblewrap \
    steam steam-jupiter-stable steam-jupiter gamescope-session-cachyos gamescope-session-steam gamescope-session-plus \
    jupiter-hw-support steamos-powerbuttond cachyos-handheld flatpak python mesa; do
    pkgver "$_pk" || continue
    j_open ""
    j_str name "$_pk"
    j_str packageVersion "$_pv"
    j_str source "$_ps"
    j_close
    ladd PKG_TXT "$_pk $_pv"
  done
  j_aclose
  t_kv "Package versions" "$(printf '%s' "${PKG_TXT:-none found}" | tr '\n' ';' | sed 's/;$//; s/;/; /g')"
}

STEAM_ROOT=
STEAM_KIND=
probe_steam() {
  t_head "Steam"
  j_open steam
  j_aopen installs
  STEAM_INSTALLS_TXT=
  for _st_c in "native|.local/share/Steam" "native|.steam/steam" "native|.steam/root" \
    "flatpak|.var/app/com.valvesoftware.Steam/data/Steam" "flatpak|.var/app/com.valvesoftware.Steam/.local/share/Steam"; do
    _st_kind=${_st_c%%|*}
    _st_rel=${_st_c#*|}
    _st_p="$H/$_st_rel"
    [ -e "$_st_p" ] || [ -L "$_st_p" ] || continue
    _st_link=
    _st_real=$_st_p
    if [ -L "$_st_p" ]; then
      _st_link=$(readlink -- "$_st_p" 2>/dev/null)
      case $_st_link in
        /*) _st_real="$R$_st_link" ;;
        *) _st_real="${_st_p%/*}/$_st_link" ;;
      esac
      tilde "$_st_link"
      _st_link=$_tp
    fi
    _st_ok=no
    if [ -d "$_st_real" ] && { [ -e "$_st_real/steam.sh" ] || [ -d "$_st_real/ubuntu12_32" ] || [ -d "$_st_real/steamui" ] || [ -d "$_st_real/package" ]; }; then
      _st_ok=yes
      if [ -z "$STEAM_ROOT" ]; then
        STEAM_ROOT=$_st_real
        STEAM_KIND=$_st_kind
      fi
    fi
    j_open ""
    j_str kind "$_st_kind"
    j_str path "$TILDE/$_st_rel"
    j_test symlink [ -n "$_st_link" ]
    j_strn linkTarget "$_st_link"
    j_bool looksLikeSteam "$_st_ok"
    j_close
    ladd STEAM_INSTALLS_TXT "$_st_kind ~/$_st_rel${_st_link:+ -> $_st_link}${_st_ok:+ (Steam files: $_st_ok)}"
  done
  j_aclose
  FLATPAK_STEAM=no
  { [ -d "$R/var/lib/flatpak/app/com.valvesoftware.Steam" ] || [ -d "$H/.local/share/flatpak/app/com.valvesoftware.Steam" ]; } && FLATPAK_STEAM=yes
  j_bool flatpakAppInstalled "$FLATPAK_STEAM"
  j_strn kind "$STEAM_KIND"
  STEAM_BRANCH=
  STEAM_BRANCH_SRC=
  _st_manifests=
  if [ -n "$STEAM_ROOT" ]; then
    lp "$STEAM_ROOT"
    tilde "$_lp"
    j_str root "$_tp"
    if [ -f "$STEAM_ROOT/package/beta" ]; then
      rd_cap "$STEAM_ROOT/package/beta"
      safe_token "$_v"
      STEAM_BRANCH=${_t:-unrecognised}
      STEAM_BRANCH_SRC="package/beta"
    else
      STEAM_BRANCH=stable
      STEAM_BRANCH_SRC="no package/beta file"
    fi
    j_aopen clientManifests
    for _st_m in "$STEAM_ROOT"/package/steam_client_*.manifest; do
      [ -f "$_st_m" ] || continue
      _st_ver=
      if small "$_st_m" 4194304; then
        _st_ver=$(run_t 5 sed -n 's/^[[:space:]]*"version"[[:space:]]*"\([0-9]\{1,20\}\)".*/\1/p' "$_st_m" 2>/dev/null | head -n 1)
      fi
      j_open ""
      j_str file "${_st_m##*/}"
      j_strn version "$_st_ver"
      j_close
      ladd _st_manifests "${_st_m##*/} version ${_st_ver:-?}"
    done
    j_aclose
  else
    j_null root
    j_aopen clientManifests
    j_aclose
  fi
  j_open clientBranch
  j_strn value "$STEAM_BRANCH"
  j_strn source "$STEAM_BRANCH_SRC"
  j_close
  j_test running [ "$PS_STEAM" -gt 0 ]
  j_num uptimeSeconds "$STEAM_UPTIME"
  # steamwebhelper command-line flags that matter for the threat model; nothing else is kept.
  true >"$WORK"
  _st_old=$IFS
  IFS=$NL
  set -f
  for _st_pid in $WEBHELPER_PIDS; do
    if [ -r "$R/proc/$_st_pid/cmdline" ]; then
      tr '\0' '\n' <"$R/proc/$_st_pid/cmdline" 2>/dev/null | awk '
        /^--no-sandbox$/ || /^--site-per-process$/ || /^--disable-site-isolation-trials$/ || /^--disable-gpu-sandbox$/ || /^--in-process-gpu$/ { print; next }
        /^--type=[a-z-]+$/ { print; next }
        /^--remote-debugging-port=[0-9]+$/ { print; next }
        /^--remote-debugging-address=/ { a = substr($0, 28); print "--remote-debugging-address=" ((a == "127.0.0.1" || a == "::1" || a == "localhost") ? "loopback" : (a == "0.0.0.0" || a == "::") ? "any" : "other"); next }
        /^--enable-features=/ { print "--enable-features"; next }
        /^--disable-features=/ { print "--disable-features"; next }' >>"$WORK"
    fi
  done
  set +f
  IFS=$_st_old
  WEBHELPER_FLAGS=$(sort -u "$WORK" 2>/dev/null)
  j_open webhelper
  j_num processes "$PS_WEBHELPER"
  j_strs flags "$WEBHELPER_FLAGS"
  j_close
  j_close
  t_kv "Installs found" "$(printf '%s' "${STEAM_INSTALLS_TXT:-none}" | tr '\n' ';' | sed 's/;$//; s/;/; /g')" \
    "Native Steam lives in ~/.local/share/Steam; the Flatpak lives under ~/.var/app."
  t_kv "Steam client update channel" "${STEAM_BRANCH:-unknown} (${STEAM_BRANCH_SRC:-no Steam found})" \
    "Stable or beta. Beta gets Steam interface changes first, which is where Bathysphere's in-Steam features may need updates."
  [ -n "$_st_manifests" ] && t_note "Client version: $(printf '%s' "$_st_manifests" | tr '\n' ';' | sed 's/;$//; s/;/; /g')"
  if [ "$PS_STEAM" -gt 0 ]; then _st_run="yes, for about ${STEAM_UPTIME:-?} s"; else _st_run=no; fi
  t_kv "Steam running" "$_st_run"
  [ -n "$WEBHELPER_FLAGS" ] && t_kv "Steam web helper flags" "$(printf '%s' "$WEBHELPER_FLAGS" | tr '\n' ' ')" \
    "Only safety-related switches are recorded, for example whether Steam's browser runs without its own sandbox."
}

probe_steamui() {
  t_head "Steam's interface files (bundler)"
  BUNDLER=unknown
  BUNDLER_CONF=none
  CLSTAMP=
  _ui_ev=
  _ui_sv=0
  _ui_sw=0
  _ui_wv=0
  _ui_ww=0
  _ui="$STEAM_ROOT/steamui"
  UI_PRESENT=no
  if [ -n "$STEAM_ROOT" ] && [ -d "$_ui" ]; then
    UI_PRESENT=yes
    _ui_i="$_ui/index.html"
    _ui_l="$_ui/library.js"
    # Steam's own files are a few kB (index.html) and a few MB (library.js). Larger files, or
    # anything that is not a regular file, are not read at all.
    if small "$_ui_i" 1048576; then
      if run_t 5 grep -q -F 'globalThis.CLSTAMP' "$_ui_i" 2>/dev/null; then
        _ui_sv=$((_ui_sv + 1))
        ladd _ui_ev "vite: index.html sets globalThis.CLSTAMP"
      fi
      if run_t 5 grep -q -F 'type="module"' "$_ui_i" 2>/dev/null; then
        _ui_sv=$((_ui_sv + 1))
        ladd _ui_ev "vite: index.html loads its scripts as ES modules (type=module)"
      fi
      if run_t 5 grep -q -F 'modulepreload' "$_ui_i" 2>/dev/null; then
        _ui_sv=$((_ui_sv + 1))
        ladd _ui_ev "vite: index.html has modulepreload links"
      fi
      if run_t 5 grep -q -E 'var[[:space:]]+CLSTAMP' "$_ui_i" 2>/dev/null; then
        _ui_sw=$((_ui_sw + 1))
        ladd _ui_ev "webpack: index.html sets var CLSTAMP"
      fi
      if run_t 5 grep -q -F 'libraries~' "$_ui_i" 2>/dev/null; then
        _ui_sw=$((_ui_sw + 1))
        ladd _ui_ev "webpack: index.html loads a libraries~ bundle"
      fi
      CLSTAMP=$(run_t 5 sed -n 's/.*CLSTAMP[[:space:]]*=[[:space:]]*"\([0-9]\{1,12\}\)".*/\1/p' "$_ui_i" 2>/dev/null | head -n 1)
    elif [ -e "$_ui_i" ] || [ -L "$_ui_i" ]; then
      ladd _ui_ev "index.html not read (not a regular readable file, or larger than 1 MiB)"
    else
      ladd _ui_ev "index.html missing"
    fi
    if small "$_ui_l" 67108864; then
      if run_t 10 grep -q -F '__vite__mapDeps' "$_ui_l" 2>/dev/null; then
        _ui_sv=$((_ui_sv + 1))
        ladd _ui_ev "vite: library.js defines __vite__mapDeps"
      fi
      if run_t 10 grep -q -F 'webpackChunksteamui' "$_ui_l" 2>/dev/null; then
        _ui_sw=$((_ui_sw + 1))
        ladd _ui_ev "webpack: library.js uses webpackChunksteamui"
      fi
    elif [ -e "$_ui_l" ] || [ -L "$_ui_l" ]; then
      ladd _ui_ev "library.js not read (not a regular readable file, or larger than 64 MiB)"
    fi
    if [ -z "$CLSTAMP" ]; then
      rd_cap "$_ui/changelist.txt"
      is_int "$_v" && [ "${#_v}" -le 12 ] && CLSTAMP=$_v
    fi
    # File-name evidence is weaker: Steam may leave files of an older build behind.
    [ -f "$_ui/sp.js" ] && _ui_ww=$((_ui_ww + 1)) && ladd _ui_ev "webpack (weak): sp.js present"
    [ -d "$_ui/libraries" ] && _ui_ww=$((_ui_ww + 1)) && ladd _ui_ev "webpack (weak): libraries/ folder present"
    _ui_num=0
    for _ui_f in "$_ui"/[0-9]*.js; do
      _ui_b=${_ui_f##*/}
      case ${_ui_b%.js} in *[!0-9]*) ;; *) [ -f "$_ui_f" ] && _ui_num=$((_ui_num + 1)) ;; esac
    done
    [ "$_ui_num" -gt 0 ] && _ui_ww=$((_ui_ww + 1)) && ladd _ui_ev "webpack (weak): $_ui_num numbered chunk files"
    _ui_c9=0
    _ui_c10=0
    for _ui_f in "$_ui"/chunk~*.js; do
      [ -f "$_ui_f" ] || continue
      _ui_id=${_ui_f##*/chunk~}
      _ui_id=${_ui_id%.js}
      case ${#_ui_id} in 9) _ui_c9=$((_ui_c9 + 1)) ;; 10) _ui_c10=$((_ui_c10 + 1)) ;; esac
    done
    [ "$_ui_c10" -gt 0 ] && _ui_wv=$((_ui_wv + 1)) && ladd _ui_ev "vite (weak): $_ui_c10 chunk~ files with 10-character ids"
    [ "$_ui_c9" -gt 0 ] && _ui_ww=$((_ui_ww + 1)) && ladd _ui_ev "webpack (weak): $_ui_c9 chunk~ files with 9-character ids"
    if [ "$_ui_sv" -gt 0 ] && [ "$_ui_sw" -eq 0 ]; then
      BUNDLER=vite
      if [ "$_ui_sv" -ge 2 ]; then BUNDLER_CONF=high; else BUNDLER_CONF=medium; fi
    elif [ "$_ui_sw" -gt 0 ] && [ "$_ui_sv" -eq 0 ]; then
      BUNDLER=webpack
      if [ "$_ui_sw" -ge 2 ]; then BUNDLER_CONF=high; else BUNDLER_CONF=medium; fi
    elif [ "$_ui_sw" -gt 0 ] && [ "$_ui_sv" -gt 0 ]; then
      BUNDLER=mixed
      BUNDLER_CONF=low
    elif [ "$_ui_wv" -gt "$_ui_ww" ]; then
      BUNDLER=vite
      BUNDLER_CONF=low
    elif [ "$_ui_ww" -gt "$_ui_wv" ]; then
      BUNDLER=webpack
      BUNDLER_CONF=low
    fi
  fi
  UI_STALE=no
  { [ "$BUNDLER" = vite ] && [ "$_ui_ww" -gt 0 ]; } && UI_STALE=yes
  { [ "$BUNDLER" = webpack ] && [ "$_ui_wv" -gt 0 ]; } && UI_STALE=yes
  j_open steamui
  j_bool present "$UI_PRESENT"
  j_strn clstamp "$CLSTAMP"
  j_str bundler "$BUNDLER"
  j_str confidence "$BUNDLER_CONF"
  j_strs evidence "$_ui_ev"
  j_bool otherBundlerFilesPresent "$UI_STALE"
  j_close
  case $BUNDLER in
    webpack) _ui_m="Steam's interface is built with Webpack, the older tool that Steam stable used until at least late November 2026. Bathysphere's in-Steam extras are written for it first." ;;
    vite) _ui_m="Steam's interface is built with Vite, the newer tool Steam beta moved to on 2026-11-19. In-Steam extras need the Vite version of Bathysphere's adapter." ;;
    mixed) _ui_m="The files disagree; please send the report so we can look." ;;
    *) _ui_m="Could not tell (Steam not found, or its interface files are missing)." ;;
  esac
  t_kv "Bundler" "$BUNDLER (confidence $BUNDLER_CONF${CLSTAMP:+, build stamp $CLSTAMP})" "$_ui_m"
  [ -n "$_ui_ev" ] && t_note "Evidence: $(printf '%s' "$_ui_ev" | tr '\n' ';' | sed 's/;$//; s/;/; /g')"
}

DECKY_INSTALLED=no
DECKY_REMNANTS=no
decky_detect() {
  DECKY_EVIDENCE=
  [ -f "$H/homebrew/services/PluginLoader" ] && ladd DECKY_EVIDENCE "$TILDE/homebrew/services/PluginLoader exists"
  [ -f "$R/etc/systemd/system/plugin_loader.service" ] && ladd DECKY_EVIDENCE "/etc/systemd/system/plugin_loader.service exists"
  [ -f "$H/.config/systemd/user/plugin_loader.service" ] && ladd DECKY_EVIDENCE "$TILDE/.config/systemd/user/plugin_loader.service exists"
  [ -n "$DECKY_EVIDENCE" ] && DECKY_INSTALLED=yes
  if [ "$DECKY_INSTALLED" = no ] && [ -d "$H/homebrew" ]; then DECKY_REMNANTS=yes; fi
}

probe_decky() {
  t_head "Decky Loader"
  decky_detect
  rd_cap "$H/homebrew/services/.loader.version"
  safe_token "$_v"
  DECKY_VERSION=$_t
  DECKY_PLUGINS=
  DECKY_PLUGINS_N=0
  DECKY_PLUGINS_READABLE=unknown
  if [ -d "$H/homebrew/plugins" ]; then
    if [ -r "$H/homebrew/plugins" ] && [ -x "$H/homebrew/plugins" ]; then
      DECKY_PLUGINS_READABLE=yes
      for _dk_d in "$H"/homebrew/plugins/*/; do
        [ -d "$_dk_d" ] || continue
        if [ "$DECKY_PLUGINS_N" -ge 64 ]; then
          DECKY_PLUGINS_N=$((DECKY_PLUGINS_N + 1))
          continue
        fi
        _dk_n=
        if small "$_dk_d/plugin.json" 1048576; then
          _dk_n=$(run_t 5 sed -n 's/.*"name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$_dk_d/plugin.json" 2>/dev/null | head -n 1)
        fi
        if [ -z "$_dk_n" ]; then
          _dk_n=${_dk_d%/}
          _dk_n=${_dk_n##*/}
        fi
        _dk_n=$(printf '%.64s' "$_dk_n" | tr -c '[:print:]' '?')
        ladd DECKY_PLUGINS "$_dk_n"
        DECKY_PLUGINS_N=$((DECKY_PLUGINS_N + 1))
      done
    else
      DECKY_PLUGINS_READABLE=no
    fi
  fi
  unit_state system plugin_loader.service
  _dk_sys=$_ua
  unit_state user plugin_loader.service
  _dk_user=$_ua
  j_open decky
  j_bool installed "$DECKY_INSTALLED"
  j_bool leftoverFolder "$DECKY_REMNANTS"
  j_strs evidence "$DECKY_EVIDENCE"
  j_strn systemUnitActive "$_dk_sys"
  j_strn userUnitActive "$_dk_user"
  j_num processes "$PS_DECKY"
  j_strn version "$DECKY_VERSION"
  j_bool pluginsFolderReadable "$DECKY_PLUGINS_READABLE"
  j_num pluginCount "$DECKY_PLUGINS_N"
  j_strs plugins "$DECKY_PLUGINS"
  j_close
  if [ "$DECKY_INSTALLED" = yes ]; then
    _dk_m="Decky is installed. Bathysphere will run next to it and never touch its files or Steam's debug switch that Decky needs."
  elif [ "$DECKY_REMNANTS" = yes ]; then
    _dk_m="Decky's service is gone but its ~/homebrew folder remains (a leftover after removing Decky)."
  else
    _dk_m="Decky is not installed."
  fi
  t_kv "Installed (version)" "$DECKY_INSTALLED${DECKY_VERSION:+, version $DECKY_VERSION}; service: ${_dk_sys:-unknown}; running processes: $PS_DECKY" "$_dk_m"
  [ "$DECKY_PLUGINS_N" -gt 0 ] && t_kv "Decky plugins (names only)" "$(printf '%s' "$DECKY_PLUGINS" | tr '\n' ';' | sed 's/;$//; s/;/; /g')"
}

probe_debugflag() {
  t_head "Steam's debug switch and local ports"
  FLAG_ANY=no
  j_open debugFlag
  j_aopen locations
  for _df_c in "native|.steam/steam" "native|.local/share/Steam" "flatpak|.var/app/com.valvesoftware.Steam/data/Steam"; do
    _df_kind=${_df_c%%|*}
    _df_rel="${_df_c#*|}/.cef-enable-remote-debugging"
    _df_f="$H/$_df_rel"
    _df_e=no
    _df_age=
    if [ -e "$_df_f" ]; then
      _df_e=yes
      FLAG_ANY=yes
      age "$_df_f"
      _df_age=$_age
    fi
    j_open ""
    j_str kind "$_df_kind"
    j_str path "$TILDE/$_df_rel"
    j_bool exists "$_df_e"
    if is_int "$_df_age"; then j_num ageDays "$((_df_age / 86400))"; else j_null ageDays; fi
    j_close
    [ "$_df_e" = yes ] && ladd FLAG_TXT "$TILDE/$_df_rel (about $((${_df_age:-0} / 86400)) days old)"
  done
  j_aclose
  _df_state="${XDG_STATE_HOME:-$HOME/.local/state}"
  case $_df_state in "$HOME"/*) _df_state="$H${_df_state#"$HOME"}" ;; *) _df_state="$R$_df_state" ;; esac
  FLAG_RECORD=no
  [ -f "$_df_state/bathysphere/steam/debug-flag.json" ] && FLAG_RECORD=yes
  if [ "$FLAG_ANY" = no ]; then
    FLAG_CREATOR=none
  elif [ "$DECKY_INSTALLED" = yes ]; then
    FLAG_CREATOR=decky
  elif [ "$FLAG_RECORD" = yes ]; then
    FLAG_CREATOR=bathysphere
  elif [ "$DECKY_REMNANTS" = yes ]; then
    FLAG_CREATOR=decky-leftover
  else
    FLAG_CREATOR=unknown
  fi
  j_bool bathysphereRecord "$FLAG_RECORD"
  j_str likelyCreator "$FLAG_CREATOR"
  j_close
  # Listening TCP sockets on the ports that matter, from the kernel's table. No connection is
  # made. 8080: Steam's debug port; 8081: SteamOS's remote-debug forward; 1337: Decky;
  # 33771: Bathysphere's own port (nothing should listen yet).
  true >"$WORK"
  PORT_SRC=none
  for _pt_f in tcp tcp6; do
    if [ -r "$R/proc/net/$_pt_f" ]; then
      PORT_SRC=proc
      if [ "$_pt_f" = tcp ]; then _pt_fam=ipv4; else _pt_fam=ipv6; fi
      awk -v us="$US" -v fam="$_pt_fam" 'NR > 1 && $4 == "0A" {
        split($2, a, ":"); addr = toupper(a[1]); port = toupper(a[2])
        if (port == "1F90") p = 8080; else if (port == "1F91") p = 8081; else if (port == "0539") p = 1337; else if (port == "83EB") p = 33771; else next
        if (fam == "ipv4") c = (addr == "00000000") ? "any" : (substr(addr, 7, 2) == "7F") ? "loopback" : "other"
        else c = (addr == "00000000000000000000000000000000") ? "any" : (addr == "00000000000000000000000001000000" || addr == "0000000000000000FFFF00000100007F") ? "loopback" : "other"
        print p us fam us c }' "$R/proc/net/$_pt_f" >>"$WORK" 2>/dev/null
    fi
  done
  if [ "$PORT_SRC" = none ] && have ss; then
    PORT_SRC=ss
    run_t 5 ss -ltnH 2>/dev/null | awk -v us="$US" '{ la = $4; n = split(la, x, ":"); p = x[n]; h = substr(la, 1, length(la) - length(p) - 1)
      if (p != "8080" && p != "8081" && p != "1337" && p != "33771") next
      fam = (index(h, ":") > 0 || index(h, "[") > 0) ? "ipv6" : "ipv4"
      c = (h == "127.0.0.1" || h == "[::1]" || h ~ /^127\./) ? "loopback" : (h == "0.0.0.0" || h == "*" || h == "[::]") ? "any" : "other"
      print p us fam us c }' >>"$WORK"
  fi
  PORTS=$(sort -u "$WORK" 2>/dev/null)
  P8080=none
  j_open ports
  j_str source "$PORT_SRC"
  j_aopen listeners
  _pt_old=$IFS
  IFS=$NL
  set -f
  for _pt_l in $PORTS; do
    IFS=$US
    # shellcheck disable=SC2086 # fields separated by \037
    set -- $_pt_l
    IFS=$_pt_old
    j_open ""
    j_num port "${1:-}"
    j_str family "${2:-}"
    j_str bind "${3:-}"
    j_close
    case ${1:-} in
      8080)
        if [ "${3:-}" != loopback ]; then P8080=${3:-other}; elif [ "$P8080" = none ]; then P8080=loopback; fi
        ;;
    esac
    ladd PORT_TXT "port ${1:-} (${2:-}, ${3:-})"
    IFS=$NL
  done
  set +f
  IFS=$_pt_old
  j_aclose
  [ "$PORT_SRC" = none ] && P8080=unknown
  j_str port8080 "$P8080"
  j_close
  case $FLAG_CREATOR in
    none) _df_m="The switch file does not exist, so Steam's debug port stays closed." ;;
    decky) _df_m="The switch exists and Decky (installed) most likely created it; Decky needs it. Bathysphere would never remove it." ;;
    bathysphere) _df_m="A Bathysphere test build created it and recorded that." ;;
    decky-leftover) _df_m="The switch exists, Decky is gone, and Decky's old folder remains: probably left behind when Decky was removed. Steam's debug port then stays open." ;;
    *) _df_m="The switch exists but no known tool claims it (you, or another tool, created it)." ;;
  esac
  t_kv "Debug switch file" "$FLAG_ANY${FLAG_TXT:+: $(printf '%s' "$FLAG_TXT" | tr '\n' ' ')}; likely creator: $FLAG_CREATOR" "$_df_m"
  case $P8080 in
    none) _pt_m="Nothing listens on port 8080." ;;
    loopback) _pt_m="Steam's debug port listens on this device only (127.0.0.1); any program running as you can control Steam through it." ;;
    any | other) _pt_m="Port 8080 listens beyond this device. Other machines on your network may reach Steam's debug port: worth fixing." ;;
    *) _pt_m="Could not read the socket table." ;;
  esac
  t_kv "Port 8080 listener" "$P8080" "$_pt_m"
  [ -n "$PORT_TXT" ] && t_note "Listeners seen: $(printf '%s' "$PORT_TXT" | tr '\n' ';' | sed 's/;$//; s/;/; /g')"
}

probe_tracker() {
  t_head "Steam's self-repair counter"
  TR_FILE="$R/tmp/steamos-short-session-tracker"
  TR_EXISTS=no
  TR_LINES=0
  if [ -f "$TR_FILE" ]; then
    TR_EXISTS=yes
    TR_LINES=
    # The script appends one short line per quick exit, so a real file is tiny.
    if small "$TR_FILE" 65536; then TR_LINES=$(run_t 5 wc -l <"$TR_FILE" 2>/dev/null | tr -d ' '); fi
    is_int "$TR_LINES" || TR_LINES=
  fi
  TR_START=no
  TR_START_AGE=
  if [ -f "$R/tmp/steamos-short-session-start" ]; then
    TR_START=yes
    age "$R/tmp/steamos-short-session-start"
    TR_START_AGE=$_age
  fi
  TR_SCRIPT=no
  [ -f "$R/usr/lib/steamos/steam-short-session-tracker" ] && TR_SCRIPT=yes
  TR_WIRED=no
  if [ -f "$R/usr/lib/systemd/user/steam-launcher.service" ] &&
    grep -q -F steam-short-session-tracker "$R/usr/lib/systemd/user/steam-launcher.service" 2>/dev/null; then
    TR_WIRED=yes
  fi
  TR_INHIBIT=no
  [ -e "$H/.config/inhibit-short-session-tracker" ] && TR_INHIBIT=yes
  TR_BACKUPS=0
  for _tr_b in "$H"/dot-steam.bak.*; do [ -e "$_tr_b" ] && TR_BACKUPS=$((TR_BACKUPS + 1)); done
  TR_SAFE=unknown
  if [ "$PS_STEAM" -gt 0 ] && is_int "$STEAM_UPTIME"; then
    # The tracker times a session from the start file's mtime, so that clock must agree too.
    if [ "$STEAM_UPTIME" -ge 90 ] && [ "${TR_LINES:-1}" = 0 ] && { ! is_int "$TR_START_AGE" || [ "$TR_START_AGE" -ge 90 ]; }; then
      TR_SAFE=yes
    else
      TR_SAFE=no
    fi
  fi
  j_open shortSessionTracker
  j_bool trackerScript "$TR_SCRIPT"
  j_bool wiredIntoSteamLauncher "$TR_WIRED"
  j_bool trackerFileExists "$TR_EXISTS"
  j_num trackerLines "$TR_LINES"
  j_bool startFileExists "$TR_START"
  j_num startFileAgeSeconds "$TR_START_AGE"
  j_bool inhibitFileExists "$TR_INHIBIT"
  j_num repairBackups "$TR_BACKUPS"
  j_bool restartWouldBeSafeNow "$TR_SAFE"
  j_close
  t_kv "Counter" "script present: $TR_SCRIPT (used by Steam's launcher: $TR_WIRED); quick-exit count: ${TR_LINES:-?}${TR_START_AGE:+; last Steam start ${TR_START_AGE}s ago}" \
    "If Steam exits within 60 s three times in a row, SteamOS and CachyOS move ~/.steam aside and reinstall Steam's base files. A count of 0 is normal. Bathysphere will only ever restart Steam after 90 s of uptime with a count of 0."
  t_kv "Earlier repairs" "$TR_BACKUPS backup folder(s) named ~/dot-steam.bak.*" \
    "Folders like that mean Steam repaired itself before. Your games are fine; please mention it."
  [ "$TR_INHIBIT" = yes ] && t_note "Auto-repair is switched off by ~/.config/inhibit-short-session-tracker."
}

probe_power() {
  t_head "Power controls (permissions; nothing is changed)"
  # The "power" object opened here is closed at the end of probe_battery.
  j_open power
  j_aopen rapl
  for _pw_z in "$R"/sys/class/powercap/intel-rapl:* "$R"/sys/class/powercap/intel-rapl-mmio:*; do
    [ -d "$_pw_z" ] || continue
    rd "$_pw_z/name"
    t "  RAPL zone ${_pw_z##*/} (${_v:-?}):"
    j_open ""
    j_str zone "${_pw_z##*/}"
    j_strn name "$_v"
    jfile_e enabled "$_pw_z/enabled"
    # The energy counter is root-only on current kernels; only its permissions are recorded.
    jfile_e energyUj "$_pw_z/energy_uj" novalue
    j_aopen constraints
    for _pw_c in 0 1 2 3; do
      [ -e "$_pw_z/constraint_${_pw_c}_name" ] || [ -e "$_pw_z/constraint_${_pw_c}_power_limit_uw" ] || continue
      j_open ""
      j_num index "$_pw_c"
      rd "$_pw_z/constraint_${_pw_c}_name"
      j_strn name "$_v"
      jfile_e maxPowerUw "$_pw_z/constraint_${_pw_c}_max_power_uw"
      jfile_e powerLimitUw "$_pw_z/constraint_${_pw_c}_power_limit_uw"
      jfile_e timeWindowUs "$_pw_z/constraint_${_pw_c}_time_window_us"
      j_close
    done
    j_aclose
    j_close
  done
  j_aclose
  j_aopen gpuClocks
  for _pw_g in "$R"/sys/class/drm/card[0-9]*; do
    [ -d "$_pw_g" ] || continue
    case ${_pw_g##*/} in *-*) continue ;; esac
    _pw_any=no
    for _pw_f in device/tile0/gt0/freq0/min_freq device/tile0/gt0/freq0/max_freq device/tile0/gt0/freq0/rp0_freq \
      device/tile0/gt0/freq0/rpn_freq device/tile0/gt0/freq0/rpe_freq device/tile0/gt0/freq0/rpa_freq \
      gt_min_freq_mhz gt_max_freq_mhz gt_RP0_freq_mhz gt_RPn_freq_mhz \
      device/power_dpm_force_performance_level device/pp_od_clk_voltage device/pp_dpm_sclk device/pp_power_profile_mode; do
      [ -e "$_pw_g/$_pw_f" ] && _pw_any=yes
    done
    [ "$_pw_any" = yes ] || continue
    t "  GPU ${_pw_g##*/}:"
    j_open ""
    j_str card "${_pw_g##*/}"
    j_aopen files
    for _pw_f in device/tile0/gt0/freq0/min_freq device/tile0/gt0/freq0/max_freq device/tile0/gt0/freq0/rp0_freq \
      device/tile0/gt0/freq0/rpn_freq device/tile0/gt0/freq0/rpe_freq device/tile0/gt0/freq0/rpa_freq \
      gt_min_freq_mhz gt_max_freq_mhz gt_RP0_freq_mhz gt_RPn_freq_mhz device/power_dpm_force_performance_level; do
      jfile_e "" "$_pw_g/$_pw_f"
    done
    # Multi-line tables: permissions only.
    for _pw_f in device/pp_od_clk_voltage device/pp_dpm_sclk device/pp_power_profile_mode; do
      jfile_e "" "$_pw_g/$_pw_f" novalue
    done
    j_aclose
    j_close
  done
  j_aclose
  _pw_cpu="$R/sys/devices/system/cpu"
  _pw_np=0
  for _pw_p in "$_pw_cpu"/cpufreq/policy[0-9]*; do [ -d "$_pw_p" ] && _pw_np=$((_pw_np + 1)); done
  t "  CPU frequency (policy0 of $_pw_np):"
  j_open cpufreq
  j_num policies "$_pw_np"
  j_aopen files
  for _pw_f in cpufreq/policy0/scaling_driver cpufreq/policy0/scaling_governor cpufreq/policy0/scaling_available_governors \
    cpufreq/policy0/energy_performance_preference cpufreq/policy0/energy_performance_available_preferences \
    cpufreq/policy0/cpuinfo_max_freq cpufreq/policy0/scaling_max_freq cpufreq/boost \
    intel_pstate/status intel_pstate/no_turbo amd_pstate/status; do
    jfile_e "" "$_pw_cpu/$_pw_f"
  done
  j_aclose
  j_close
  t "  Platform profile:"
  j_open platformProfile
  jfile_e current "$R/sys/firmware/acpi/platform_profile"
  jfile_e choices "$R/sys/firmware/acpi/platform_profile_choices"
  j_close
  j_aopen hwmon
  HWMON_NAMES=
  for _pw_h in "$R"/sys/class/hwmon/hwmon[0-9]*; do
    [ -d "$_pw_h" ] || continue
    rd "$_pw_h/name"
    _pw_hn=$_v
    ladd HWMON_NAMES "$_pw_hn"
    t "  hwmon ${_pw_h##*/} (${_pw_hn:-?}):"
    j_open ""
    j_str hwmon "${_pw_h##*/}"
    j_strn name "$_pw_hn"
    j_aopen files
    for _pw_f in power1_cap power1_cap_max power1_cap_min power2_cap power2_cap_max pwm1 pwm1_enable fan1_input temp1_input; do
      jfile_e "" "$_pw_h/$_pw_f"
    done
    j_aclose
    j_close
  done
  j_aclose
  t_kv "Summary" "hwmon sensors: $(printf '%s' "$HWMON_NAMES" | tr '\n' ' ')" \
    "These are the files power tools change (TDP limits, GPU clocks, energy preference). Bathysphere never writes them; it needs SteamOS Manager or a separate system package to change them. Files that only root can read show no value."
}

probe_battery() {
  t_head "Battery and charger"
  j_aopen supplies
  for _bt_p in "$R"/sys/class/power_supply/*; do
    [ -d "$_bt_p" ] || continue
    rd "$_bt_p/type"
    _bt_t=$_v
    rd "$_bt_p/scope"
    _bt_s=$_v
    # Batteries inside controllers and mice report scope=Device; they are skipped.
    [ "$_bt_s" = Device ] && continue
    case $_bt_t in Battery | Mains | USB | USB_C | USB_PD) ;; *) continue ;; esac
    j_open ""
    j_str name "${_bt_p##*/}"
    j_str type "$_bt_t"
    if [ "$_bt_t" = Battery ]; then
      rd "$_bt_p/status"
      _bt_st=$_v
      rd "$_bt_p/capacity"
      _bt_c=$_v
      j_strn status "$_bt_st"
      j_num capacityPercent "$_bt_c"
      t_kv "Battery ${_bt_p##*/}" "${_bt_c:-?}% (${_bt_st:-?})"
      jfile_e chargeControlEndThreshold "$_bt_p/charge_control_end_threshold"
      jfile_e chargeControlStartThreshold "$_bt_p/charge_control_start_threshold"
      jfile_e chargeBehaviour "$_bt_p/charge_behaviour"
    else
      rd "$_bt_p/online"
      j_num online "$_v"
      t_kv "Charger ${_bt_p##*/}" "online: ${_v:-?}"
    fi
    j_close
  done
  j_aclose
  j_close
  t_note "What this means: a charge-limit file (charge_control_end_threshold) is what lets SteamOS Manager stop charging at, say, 80%."
}

probe_display() {
  t_head "Display"
  j_open display
  j_aopen connectors
  for _dp_c in "$R"/sys/class/drm/card[0-9]*-*; do
    [ -d "$_dp_c" ] || continue
    rd "$_dp_c/status"
    _dp_s=$_v
    rd "$_dp_c/modes"
    _dp_m=$_v
    # The EDID (which holds the panel's serial number) is never read.
    j_open ""
    j_str connector "${_dp_c##*/}"
    j_strn status "$_dp_s"
    j_strn preferredMode "$_dp_m"
    j_close
    [ "$_dp_s" = connected ] && t_kv "Screen ${_dp_c##*/}" "${_dp_m:-unknown mode}" \
      "The panel's native resolution (the first mode the kernel lists). Bathysphere's overlay sizes itself from it."
  done
  j_aclose
  DP_XR=
  DP_XR_GS=
  if have xrandr; then
    # Only a local display (:N or :N.M, a socket on this device): a display such as
    # localhost:10.0 (SSH forwarding) or host:0 would make xrandr open a network connection.
    _dp_local=no
    case ${DISPLAY:-} in :[0-9]* | :[0-9]*.[0-9]*) case ${DISPLAY#:} in *[!0-9.]*) ;; *) _dp_local=yes ;; esac ;; esac
    if [ "$_dp_local" = yes ]; then
      DP_XR=$(run_t 5 xrandr --current 2>/dev/null | sed -n 's/.*current \([0-9]*\) x \([0-9]*\).*/\1x\2/p' | head -n 1)
    fi
    if [ "$MODE" = game ] && [ "$GS_X_LIVE" = yes ] && [ "$GS_X" != "${DISPLAY:-}" ]; then
      DP_XR_GS=$(run_t 5 env DISPLAY="$GS_X" xrandr --current 2>/dev/null | sed -n 's/.*current \([0-9]*\) x \([0-9]*\).*/\1x\2/p' | head -n 1)
    fi
  fi
  j_strn xrandrCurrent "$DP_XR"
  j_strn gamescopeXrandrCurrent "$DP_XR_GS"
  j_close
  [ -n "$DP_XR" ] && t_kv "Current desktop size (xrandr)" "$DP_XR"
  [ -n "$DP_XR_GS" ] && t_kv "Current Game Mode size (xrandr on gamescope's display)" "$DP_XR_GS"
}

probe_storage() {
  t_head "Storage"
  ST_TOTAL=
  ST_FREE=
  _sg=$(run_t 5 df -Pk "$H" 2>/dev/null | awk 'NR == 2 { print $2 " " $4 }')
  _sg_t=${_sg%% *}
  _sg_f=${_sg#* }
  is_int "$_sg_t" && ST_TOTAL=$((_sg_t / 1024))
  is_int "$_sg_f" && ST_FREE=$((_sg_f / 1024))
  j_open storage
  j_num homeTotalMiB "$ST_TOTAL"
  j_num homeFreeMiB "$ST_FREE"
  j_close
  t_kv "Free space in your home folder" "${ST_FREE:-?} MiB of ${ST_TOTAL:-?} MiB" "Bathysphere needs about 100 MiB."
}

# ---------------------------------------------------------------------------------------------
# Summary, deny list and redaction
# ---------------------------------------------------------------------------------------------

PROFILE=other
# Globals filled by the probes (set here so nothing leaks in from the environment).
DMI_VENDOR='' DMI_PRODUCT='' DMI_BOARD='' DMI_BIOS='' DEV_NAME='' PKG_TXT='' SOM_PROPS_TXT=''
SOM_IFACES='' SOM_OWNED=unknown SOM_HAS_TDP=no FLAG_TXT='' PORT_TXT='' STEAM_INSTALLS_TXT='' HHD_UNITS=''
MODE=unknown GS_X='' GS_X_LIVE=unknown GS_VERSION='' OS_ID='' OS_LABEL='' KERNEL='' LANDLOCK_ABI=''
LANDLOCK_STATUS=unknown SECCOMP_OK=unknown UNS_BWRAP_ALL=not-run SYSTEMD_USER_STATE=unknown
STEAM_BRANCH='' BUNDLER=unknown FLAG_ANY=no FLAG_CREATOR=none P8080=unknown TR_LINES='' ST_FREE=''
DECKY_EVIDENCE='' MODE_EVIDENCE='' WEBHELPER_FLAGS='' HWMON_NAMES='' SOM_REMOTES='' DECKY_PLUGINS=''
TR_BACKUPS=0 SOM_PKG='' SOM_BIN=no NOTES='' SOM_REMOTE_TDP=no DECKY_INSTALLED=no TR_START_AGE=''
pick_profile() {
  case $OS_ID in
    steamos) case $DMI_PRODUCT in Jupiter | Galileo) PROFILE=deck-stock ;; *) PROFILE=steamos-other ;; esac ;;
    cachyos)
      if [ "$DMI_VENDOR" = ONE-NETBOOK ] && [ "$DMI_PRODUCT" = "ONEXPLAYER 3" ]; then PROFILE=cachyos-oxp3; else PROFILE=cachyos-other; fi
      ;;
    bazzite) PROFILE=bazzite ;;
    *) PROFILE=other ;;
  esac
}

write_summary() {
  if [ "$LANDLOCK_STATUS" = available ]; then _sm_ll=yes; elif [ "$LANDLOCK_STATUS" = unknown ]; then _sm_ll=unknown; else _sm_ll=no; fi
  # SPEC 5.1: Full = bubblewrap + Landlock + seccomp; NoBwrap = Landlock + seccomp ("reduced");
  # without Landlock the host refuses to start sandboxes.
  case $UNS_BWRAP_ALL in ok) _sm_ns=yes ;; failed) _sm_ns=no ;; *) _sm_ns=unknown ;; esac
  if [ "$_sm_ll" = no ]; then
    SM_SANDBOX=none
  elif [ "$_sm_ll" = yes ] && [ "$SECCOMP_OK" = yes ]; then
    if [ "$_sm_ns" = yes ]; then SM_SANDBOX=full; else SM_SANDBOX=reduced; fi
  else
    SM_SANDBOX=unknown
  fi
  # Short notes for the developer about combinations that matter for the plan.
  NOTES=
  if [ "$FLAG_CREATOR" = decky-leftover ]; then
    ladd NOTES "Steam's debug switch is still on although Decky was removed, so port 8080 opens whenever Steam starts. Nothing else may need it; this script never touches it."
  fi
  case $P8080 in any | other) ladd NOTES "Steam's debug port 8080 listens beyond this device. Treat that as a security problem." ;; esac
  if is_int "$TR_LINES" && [ "$TR_LINES" -gt 0 ]; then
    ladd NOTES "Steam exited quickly $TR_LINES time(s) in a row just before this run. Do not restart Steam now: 3 in a row trigger its self-repair (re-plan B7)."
  fi
  if [ "$TR_BACKUPS" -gt 0 ]; then ladd NOTES "Steam has repaired itself before ($TR_BACKUPS ~/dot-steam.bak.* folder(s))."; fi
  # Plugin folders left behind after Decky itself was removed do not run, so these two notes need
  # Decky installed.
  if [ "$DECKY_INSTALLED" = yes ]; then
    case "$NL$DECKY_PLUGINS" in
      *"${NL}OXP3Deck$NL"*)
        if [ "$SOM_REMOTE_TDP" = yes ]; then
          ladd NOTES "Decky's OXP3Deck is installed and a SteamOS Manager remotes.d file mentions TdpLimit1: OXP3Deck pauses its own TDP control while such a file exists (re-plan B10)."
        fi
        ;;
    esac
    case "$NL$DECKY_PLUGINS" in
      *"${NL}EnhancedGV$NL"*) ladd NOTES "Decky's EnhancedGV is installed; it would draw a second panel next to Bathysphere's (re-plan B10)." ;;
    esac
  fi
  if [ "$DECKY_INSTALLED" = yes ] && [ "$BUNDLER" = vite ]; then
    ladd NOTES "Steam's interface here is a Vite build; Decky 3.x supports only Webpack builds."
  fi
  if [ "$PROFILE" = cachyos-oxp3 ] && [ "$SOM_BIN" = no ]; then
    ladd NOTES "steamos-manager is not installed. CachyOS's hardware detection does not set it up for the ONEXPLAYER 3; Steam's TDP slider and Bathysphere's hardware controls need it (re-plan B1, D15)."
  fi
  if [ "$SOM_BIN" = yes ] && [ "$SOM_OWNED" != yes ]; then
    ladd NOTES "SteamOS Manager is installed but not running in this session (normal in Desktop Mode); its interfaces were not listed."
  fi
  if [ "$MODE" != game ] && [ "$PROFILE" = cachyos-oxp3 ]; then
    ladd NOTES "Run this again over SSH while Game Mode is up to get the gamescope and SteamOS Manager answers from Game Mode."
  fi
  if [ "$SM_SANDBOX" = none ]; then ladd NOTES "Without Landlock, Bathysphere refuses to start plugins on this system."; fi
  j_open summary
  j_str profile "$PROFILE"
  j_str device "$DEV_NAME"
  j_str system "$OS_LABEL"
  j_str mode "$MODE"
  j_str sandbox "$SM_SANDBOX"
  j_num landlockAbi "$LANDLOCK_ABI"
  j_str systemdUser "$SYSTEMD_USER_STATE"
  j_strn gamescopeVersion "$GS_VERSION"
  j_str steamosManagerRunning "$SOM_OWNED"
  j_bool tdpLimit1 "$SOM_HAS_TDP"
  j_strn steamBranch "$STEAM_BRANCH"
  j_str steamuiBundler "$BUNDLER"
  j_bool debugFlag "$FLAG_ANY"
  j_str debugFlagCreator "$FLAG_CREATOR"
  j_str port8080 "$P8080"
  j_bool decky "$DECKY_INSTALLED"
  j_num shortSessionTrackerLines "$TR_LINES"
  j_num homeFreeMiB "$ST_FREE"
  j_strs notes "$NOTES"
  j_close

  {
    say "Bathysphere device probe $PROBE_VERSION (tester kit v0)"
    say "Report schema: $REPORT_SCHEMA"
    [ -n "$R" ] && say "TEST RUN: this report was read from a fake system, not from a real device."
    say ""
    say "Every value below was read from this device. Personal details (names, Steam IDs, network"
    say "addresses, serial numbers, your user name) are left out or replaced with [brackets]."
    say ""
    say "== Summary =="
    say "Device:            $DEV_NAME"
    say "System:            $OS_LABEL, kernel ${KERNEL:-?}"
    say "Mode right now:    $MODE"
    say "Plugin sandbox:    $SM_SANDBOX (Landlock ${LANDLOCK_ABI:+ABI }${LANDLOCK_ABI:-$LANDLOCK_STATUS}, bubblewrap sandbox works: $_sm_ns, seccomp: $SECCOMP_OK)"
    say "User services:     systemd --user $SYSTEMD_USER_STATE"
    say "gamescope version: ${GS_VERSION:-not found}"
    say "SteamOS Manager:   running: $SOM_OWNED, TDP slider interface: $SOM_HAS_TDP"
    say "Steam:             ${STEAM_KIND:-not found}, channel ${STEAM_BRANCH:-?}, interface bundler $BUNDLER"
    say "Debug switch:      $FLAG_ANY (likely from: $FLAG_CREATOR), port 8080: $P8080"
    say "Decky Loader:      $DECKY_INSTALLED"
    say "Self-repair count: ${TR_LINES:-?} (0 is normal)"
    say "Free space:        ${ST_FREE:-?} MiB"
    case $SM_SANDBOX in
      full) say "What this means: everything Bathysphere's plugin sandbox needs is present." ;;
      reduced) say "What this means: plugins can be sandboxed, but bubblewrap's outer box did not work here (reduced isolation)." ;;
      none) say "What this means: this system lacks what Bathysphere needs to sandbox plugins." ;;
      *) say "What this means: some sandbox checks could not run (a tool was missing); the details below say which." ;;
    esac
    if [ -n "$NOTES" ]; then
      say ""
      say "Notes:"
      _sm_old=$IFS
      IFS=$NL
      set -f
      for _sm_n in $NOTES; do say "  - $_sm_n"; done
      set +f
      IFS=$_sm_old
    fi
  } >&5
}

DENY=
deny_add() {
  [ -n "$2" ] || return 0
  case $2 in *"$NL"* | *"$TAB"*) return 0 ;; esac
  DENY="$DENY$1$TAB$2$NL"
}

# Personal words to remove from the report if they ever appear in it. They are read only into
# memory (never written) and handed to the redaction pass through its environment.
build_deny() {
  deny_add user "$U_NAME"
  rd "$R/proc/sys/kernel/hostname"
  _bd_h=$_v
  if [ -z "$_bd_h" ]; then
    rd "$R/etc/hostname"
    _bd_h=$_v
  fi
  case $(lower "$_bd_h") in
    '' | steamdeck | localhost | localhost.localdomain | cachyos | cachyos-handheld | bazzite | archlinux | fedora | ubuntu | debian | steamos | '(none)') ;;
    *)
      deny_add host "$_bd_h"
      deny_add host "${_bd_h%%.*}"
      ;;
  esac
  _bd_old=$IFS
  for _bd_sr in "$H/.local/share/Steam" "$H/.steam/steam" "$H/.steam/root" "$H/.var/app/com.valvesoftware.Steam/data/Steam" \
    "$H/.var/app/com.valvesoftware.Steam/.local/share/Steam"; do
    _bd_f="$_bd_sr/config/loginusers.vdf"
    if small "$_bd_f" 4194304; then
      _bd_x=$(sed -n -E 's/^[[:space:]]*"PersonaName"[[:space:]]+"(.*)"[[:space:]]*$/\1/p' "$_bd_f" 2>/dev/null | sed 's/\\"/"/g')
      IFS=$NL
      set -f
      for _bd_w in $_bd_x; do deny_add persona "$_bd_w"; done
      set +f
      IFS=$_bd_old
      _bd_x=$(sed -n -E 's/^[[:space:]]*"AccountName"[[:space:]]+"(.*)"[[:space:]]*$/\1/p' "$_bd_f" 2>/dev/null)
      IFS=$NL
      set -f
      for _bd_w in $_bd_x; do deny_add steam-account "$_bd_w"; done
      set +f
      IFS=$_bd_old
      _bd_x=$(sed -n -E 's/^[[:space:]]*"(7656119[0-9]{10})"[[:space:]]*$/\1/p' "$_bd_f" 2>/dev/null)
      IFS=$NL
      set -f
      for _bd_w in $_bd_x; do
        deny_add steamid "$_bd_w"
        is_int "$_bd_w" && deny_add account "$((_bd_w - 76561197960265728))"
      done
      set +f
      IFS=$_bd_old
    fi
    for _bd_u in "$_bd_sr"/userdata/*; do
      [ -d "$_bd_u" ] || continue
      _bd_b=${_bd_u##*/}
      is_int "$_bd_b" && deny_add account "$_bd_b"
    done
  done
  for _bd_f in "$H/.steam/registry.vdf" "$H/.var/app/com.valvesoftware.Steam/.steam/registry.vdf"; do
    if small "$_bd_f" 4194304; then
      _bd_x=$(sed -n -E 's/^[[:space:]]*"AutoLoginUser"[[:space:]]+"(.*)"[[:space:]]*$/\1/p' "$_bd_f" 2>/dev/null)
      IFS=$NL
      set -f
      for _bd_w in $_bd_x; do deny_add steam-account "$_bd_w"; done
      set +f
      IFS=$_bd_old
    fi
  done
}

# The redaction pass. Input: one output file; environment: BP_HOME, BP_USER, BP_DENY (tag<TAB>word
# lines), BP_SELF (this script, whose words are never treated as personal). In JSON only the value
# part of a line is changed, so keys stay intact. Counts per category go to the file in -v cf.
# shellcheck disable=SC2016 # an awk program, not shell
REDACT_AWK='
# Is the dotted quad M in 10/8, 100.64/10, 169.254/16, 172.16/12 or 192.168/16? Those are always
# addresses, even where a version may stand (SPEC 10.1).
function priv4(m,    o) {
  split(m, o, "."); o[1] += 0; o[2] += 0
  return o[1] == 10 || (o[1] == 100 && o[2] >= 64 && o[2] <= 127) || (o[1] == 169 && o[2] == 254) ||
    (o[1] == 172 && o[2] >= 16 && o[2] <= 31) || (o[1] == 192 && o[2] == 168)
}
# ip4 M: replace this dotted quad? Not 127.0.0.1 or 0.0.0.0, and on a version line (vline) only
# the private ranges.
function ip4(m,    o, n, i) {
  if (m == "127.0.0.1" || m == "0.0.0.0") return 0
  n = split(m, o, ".")
  for (i = 1; i <= n; i++) if (length(o[i]) > 3 || o[i] + 0 > 255) return 0
  if (vline && !priv4(m)) return 0
  return 1
}
# Is the dotted quad between PRE and POST a whole token, the way bathys-proto reads one (a run of
# digits and dots, its end dots left off)? No digit next to it, also past dots: "at 10.0.0.2."
# and "host.10.0.0.5" hold one, "1.2.3.4.5" does not.
function ip4_alone(pre, post,    i) {
  i = length(pre)
  while (i > 0 && substr(pre, i, 1) == ".") i--
  if (i > 0 && substr(pre, i, 1) ~ /[0-9]/) return 0
  i = 1
  while (i <= length(post) && substr(post, i, 1) == ".") i++
  return !(i <= length(post) && substr(post, i, 1) ~ /[0-9]/)
}
# Is this line about a version (SPEC 10.1)? In JSON its key is one of VERSION_KEYS (exactly); in
# text the last word of its label (the words before its first colon) is one, in any case. A value
# in a JSON array is never one.
function version_line(pre, line,    k, c, w, nw, j) {
  if (kind == "json") {
    if (pre == "") return 0
    k = pre; sub(/^[ \t]*"/, "", k); sub(/": $/, "", k)
    return (k in vkey)
  }
  c = index(line, ":"); if (c < 2) return 0
  k = tolower(substr(line, 1, c - 1)); gsub(/[][()]/, " ", k)
  nw = split(k, w, /[ \t]+/)
  for (j = nw; j > 0; j--) if (w[j] != "") return (w[j] in vkeyl)
  return 0
}
# Patterns use + and * only: mawk does not return the longest match for chains of ?.
function rx(s, re, tag, rep, bound,    out, m, b, a, ok) {
  out = ""
  while (s != "" && match(s, re)) {
    m = substr(s, RSTART, RLENGTH); a = substr(s, RSTART + RLENGTH, 1)
    b = (RSTART > 1) ? substr(s, RSTART - 1, 1) : substr(out, length(out), 1)
    ok = !(bound != "" && (b ~ bound || a ~ bound))
    if (ok && tag == "ip" && index(m, ".") > 0) ok = ip4_alone(out substr(s, 1, RSTART - 1), substr(s, RSTART + RLENGTH)) && ip4(m)
    if (!ok) { out = out substr(s, 1, RSTART); s = substr(s, RSTART + 1); continue }
    out = out substr(s, 1, RSTART - 1) rep; s = substr(s, RSTART + RLENGTH); cnt[tag]++
  }
  return out s
}
function lit(s, w, rep, rb, tag,    out, i, n, a) {
  n = length(w); out = ""
  if (n == 0) return s
  while ((i = index(s, w)) > 0) {
    a = substr(s, i + n, 1)
    if (rb != "" && a ~ rb) { out = out substr(s, 1, i + n - 1); s = substr(s, i + n); continue }
    out = out substr(s, 1, i - 1) rep; s = substr(s, i + n); cnt[tag]++
  }
  return out s
}
# How a string can look in an output file: as is (report.txt), with non-printable bytes as "?"
# (what j_esc and the Decky name filter do), and JSON-escaped after that (report.json).
function mangle(w,    o, i, c) {
  o = ""
  for (i = 1; i <= length(w); i++) { c = substr(w, i, 1); o = o ((c >= " " && c <= "~") ? c : "?") }
  return o
}
function jesc(w,    o, i, c) {
  o = ""
  for (i = 1; i <= length(w); i++) { c = substr(w, i, 1); o = o ((c == "\\" || c == "\"") ? "\\" c : c) }
  return o
}
function addform(arr, n, v,    k) {
  for (k = 1; k <= n; k++) if (arr[k] == v) return n
  arr[n + 1] = v
  return n + 1
}
# forms W ARR N: append the forms of W to ARR[N+1..], skipping duplicates; returns the new count.
function forms(w, arr, n) {
  n = addform(arr, n, w); n = addform(arr, n, mangle(w))
  return addform(arr, n, jesc(mangle(w)))
}
function word(s, w, tag,    out, lw, i, n, b, a) {
  lw = tolower(w); n = length(w); out = ""
  while ((i = index(tolower(s), lw)) > 0) {
    b = (i > 1) ? substr(s, i - 1, 1) : substr(out, length(out), 1); a = substr(s, i + n, 1)
    if (b ~ /[A-Za-z0-9]/ || a ~ /[A-Za-z0-9]/) { out = out substr(s, 1, i); s = substr(s, i + 1); continue }
    out = out substr(s, 1, i - 1) "[" tag "]"; s = substr(s, i + n); cnt[tag]++
  }
  return out s
}
BEGIN {
  H = "[0-9A-Fa-f]"; H2 = H H; H4 = H2 H2; H8 = H4 H4
  MAC = H2 ":" H2 ":" H2 ":" H2 ":" H2 ":" H2
  MACD = H2 "-" H2 "-" H2 "-" H2 "-" H2 "-" H2
  UUID = H8 "-" H4 "-" H4 "-" H4 "-" H8 H4
  SID = "7656119[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]"
  HEX32 = H8 H8 H8 H8 H "*"
  IP4 = "[0-9]+\\.[0-9]+\\.[0-9]+\\.[0-9]+"
  G = H "+"
  IP6F = G ":" G ":" G ":" G ":" G ":" G ":" G ":" G
  IP6C = G "(:" G ")*::(" G "(:" G ")*)?"
  EMAIL = "[A-Za-z0-9._%+-]+@[A-Za-z][A-Za-z0-9-]*(\\.[A-Za-z0-9-]+)*\\.[A-Za-z][A-Za-z]+"
  home = ENVIRON["BP_HOME"]; user = ENVIRON["BP_USER"]; self = ENVIRON["BP_SELF"]
  # SPEC 10.1 (bathys-proto doctor::VERSION_KEYS): a dotted four-part number is a version, not an
  # address, only under these keys.
  n = split("version versionId buildId clientBuild kernel", vk, " ")
  for (i = 1; i <= n; i++) { vkey[vk[i]] = 1; vkeyl[tolower(vk[i])] = 1 }
  # Words that are never personal even when they are also a user name (the Deck user is "deck").
  n = split("deck steam steamdeck steamos valve user root admin home gamer player linux arch bazzite cachyos holo", cw, " ")
  for (i = 1; i <= n; i++) voc[cw[i]] = 1
  if (self != "") {
    while ((getline ln < self) > 0) {
      ln = tolower(ln)
      while (match(ln, /[a-z0-9_]+/)) { voc[substr(ln, RSTART, RLENGTH)] = 1; ln = substr(ln, RSTART + RLENGTH) }
    }
    close(self)
  }
  nd = 0; ndl = split(ENVIRON["BP_DENY"], dl, "\n")
  for (i = 1; i <= ndl; i++) {
    p = index(dl[i], "\t"); if (p == 0) continue
    tg = substr(dl[i], 1, p - 1); w = substr(dl[i], p + 1)
    if (w ~ /^[0-9]+$/) { if (length(w) < 5) continue } else if (length(w) < 3) continue
    if (tolower(w) in voc) { skipped++; continue }
    n0 = nd; nd = forms(w, dw, nd)
    for (k = n0 + 1; k <= nd; k++) dt[k] = tg
  }
  # Home folder prefixes (longest first) and the user name, in every form.
  np = 0
  if (user != "") np = forms("/var/home/" user, pv, np)
  if (home != "" && home != "/") np = forms(home, pv, np)
  if (user != "") np = forms("/home/" user, pv, np)
  nu = 0
  if (user != "") nu = forms(user, uv, nu)
}
{
  line = $0; pre = ""
  if (kind == "json" && match(line, /^[ \t]*"[A-Za-z0-9_.@-]*": /)) { pre = substr(line, 1, RLENGTH); line = substr(line, RLENGTH + 1) }
  for (i = 1; i <= np; i++) line = lit(line, pv[i], "~", "[A-Za-z0-9_.-]", "home")
  for (i = 1; i <= nu; i++) {
    line = lit(line, "USER=" uv[i], "USER=<user>", "[A-Za-z0-9_.-]", "user")
    line = lit(line, "LOGNAME=" uv[i], "LOGNAME=<user>", "[A-Za-z0-9_.-]", "user")
    line = lit(line, "@" uv[i] ".", "@<user>.", "", "user")
  }
  line = rx(line, SID, "steamid", "[steamid]", "")
  line = rx(line, "userdata/[0-9]+", "account", "userdata/<account>", "")
  line = rx(line, MAC, "mac", "[mac]", "")
  line = rx(line, MACD, "mac", "[mac]", "")
  line = rx(line, UUID, "uuid", "[uuid]", "")
  line = rx(line, EMAIL, "email", "[email]", "")
  vline = version_line(pre, line)
  line = rx(line, IP4, "ip", "[ip]", "")
  line = rx(line, IP6F, "ip", "[ip]", "")
  line = rx(line, IP6C, "ip", "[ip]", "[0-9A-Fa-f:]")
  line = rx(line, HEX32, "hex", "[hex]", "[0-9A-Za-z]")
  for (i = 1; i <= nd; i++) line = word(line, dw[i], dt[i])
  print pre line
}
END {
  for (k in cnt) printf "%s %d\n", k, cnt[k] >> cf
  if (skipped) printf "common-word-not-redacted %d\n", skipped >> cf
}'

# redact_file FILE json|text COUNTSFILE: rewrite FILE in place through the redaction pass.
redact_file() {
  BP_HOME=$HOME BP_USER=$U_NAME BP_DENY=$DENY BP_SELF=$SELF \
    awk -v kind="$2" -v cf="$3" "$REDACT_AWK" "$1" >"$1.redact" &&
    mv -f -- "$1.redact" "$1"
}

redact_all() {
  true >"$OUT/.counts"
  for _ra_f in "$OUT"/*; do
    [ -f "$_ra_f" ] || continue
    case $_ra_f in *.json) _ra_k=json ;; *) _ra_k=text ;; esac
    if ! redact_file "$_ra_f" "$_ra_k" "$OUT/.counts"; then
      # Never keep a file that could not be redacted.
      drop "$_ra_f" "$_ra_f.redact"
      say "Warning: the redaction pass failed on ${_ra_f##*/}, so that file was deleted."
    fi
  done
  {
    say "Redaction pass over every file in this folder (counts only):"
    if [ -s "$OUT/.counts" ]; then
      awk '{ c[$1] += $2 } END { for (k in c) printf "  %s: %d\n", k, c[k] }' "$OUT/.counts" | sort
    else
      say "  nothing needed replacing"
    fi
  } >"$OUT/redaction.txt"
  drop "$OUT/.counts"
}

# ---------------------------------------------------------------------------------------------
# Probe table, consent, main
# ---------------------------------------------------------------------------------------------

PROBES="device|G5|Device model, CPU, GPU, memory|DMI vendor, product, board and BIOS version (never serial numbers or UUIDs), CPU and GPU vendor, memory size
os|HS1 HS3|Operating system and kernel|os-release name, version, variant and update channel; kernel version
lsm|HS3 HS4|Kernel security modules|the active list, the Landlock ABI (python3, one harmless system call), AppArmor, SELinux, Yama
userns|HS2|User namespaces and sandbox test runs|kernel settings, plus three harmless runs of the do-nothing program true (unshare -Ur, bwrap --unshare-user, bwrap --unshare-all)
seccomp|HS2|Seccomp|whether the kernel offers seccomp filters
bwrap|HS2|bubblewrap|path, version, setuid bit, package version
cgroup|HS2|cgroups|cgroup v2 and the controllers your user manager may hand out
systemd|HS1 KC1|Session services|systemctl --user is-system-running, XDG_RUNTIME_DIR, read-only state of the Game Mode, Steam, SteamOS Manager, Decky and power units
session|HS1|Game Mode or Desktop Mode|from unit states and process names (counts only)
gamescope|L0-8 L1-5|gamescope|version (package database or the binary's text; gamescope is never run), the session environment file (display names and Steam feature flags only), Lua script folders (counts)
steamos-manager|L0-1 L0-3 L0-12|SteamOS Manager|binary, units, bus names; interfaces and property values through introspection, only if it already runs; device profiles and remotes
services|L1-9 L1-10 L0-3|Input and power services|InputPlumber, Handheld Daemon, PowerStation, power-profiles-daemon, tuned-ppd, steamos-powerbuttond: package, unit, bus name; package versions
steam|D15|Steam install and channel|native or Flatpak, client update channel (package/beta), client manifest versions, whether Steam runs, safety-related steamwebhelper switches
steamui|D3 B4 KC8|Steam interface bundler|Webpack or Vite, decided from steamui/index.html, library.js and file names
decky|K3 B10|Decky Loader|install evidence, version, plugin names (read only)
debugflag|K3 L2-1|Debug switch and local ports|Steam's .cef-enable-remote-debugging file (exists, likely creator) and listeners on ports 8080, 8081, 1337 and 33771 from the kernel's socket table
tracker|B7 KC6|Steam self-repair counter|the short-session tracker file, last Steam start, the opt-out file, earlier repair folders
power|G6 B1|Power control files|RAPL zones and limits, GPU clock files, CPU energy preference and boost, platform profile, hwmon names: permissions, and values of world-readable files only
battery|L0-1|Battery and charger|level, status, charger state, charge-limit file permissions
display|L1-5|Display|connected screens and their native mode (never the EDID), xrandr's current size if a display is reachable
storage|K1|Free space|free space in your home folder"

usage() {
  say "Usage: sh bathys-probe.sh [--yes] [--dry-run]"
  say ""
  say "  --yes      answer yes to every question (start, pack the report)"
  say "  --dry-run  list what would be looked at; write nothing"
  say "  --help     this text"
  say ""
  say "Reads facts about this device for Bathysphere's developer, shows you the report,"
  say "and packs it into ~/bathys-probe-<time>.tar.gz if you agree. See README.md."
}

dry_run() {
  say "Bathysphere device probe $PROBE_VERSION: dry run. Nothing is read or written."
  say ""
  say "It would run these read-only probes (checklist items in brackets):"
  _dr_n=0
  _dr_old=$IFS
  IFS=$NL
  set -f
  for _dr_l in $PROBES; do
    IFS='|'
    # shellcheck disable=SC2086 # id|items|label|description
    set -- $_dr_l
    IFS=$_dr_old
    _dr_n=$((_dr_n + 1))
    printf '  %2d. %s [%s]: %s\n' "$_dr_n" "$3" "$2" "$4"
    IFS=$NL
  done
  set +f
  IFS=$_dr_old
  say ""
  say "It would write only ~/bathys-probe-<time>/ (report.txt, report.json, redaction.txt) and,"
  say "if you agree at the end, ~/bathys-probe-<time>.tar.gz."
}

intro() {
  say "Bathysphere device probe $PROBE_VERSION (tester kit v0)"
  say ""
  say "This looks at your device and writes a short report for Bathysphere's developer"
  say "(Featherwolf). It only reads; it changes nothing."
  say ""
  say "What it does:"
  say "  - reads your device model, system version and which system services are installed"
  say "  - checks the sandbox features the system offers, with three harmless test runs of the"
  say "    program 'true' (a program that does nothing) inside a throwaway sandbox"
  say "  - reads a few Steam files to see which version of Steam's interface you have"
  say "  - asks, read-only, which hardware controls SteamOS Manager offers"
  say ""
  say "What it never does:"
  say "  - ask for your password or use sudo"
  say "  - install, change, start, stop or restart anything (Steam keeps running as it is)"
  say "  - touch Decky Loader, Steam's settings or Steam's debug switch"
  say "  - connect to the internet or send anything anywhere"
  say "  - read your friends, games, library, chats or personal files"
  say ""
  say "To keep your Steam name, account name and Steam ID out of the report, it reads them from"
  say "Steam's login file (loginusers.vdf) into memory and removes them wherever they would appear."
  say "They are never written down."
  say ""
  say "It writes only these two, in your home folder:"
  say "  ~/bathys-probe-$TS/          the report (plain text and JSON)"
  say "  ~/bathys-probe-$TS.tar.gz    a packed copy to send, made only if you say yes at the end"
  say ""
  say "It takes about a minute. You will see the whole report before anything is packed."
  say "Press Ctrl+C to stop at any time; the unfinished report is then deleted."
  say "To undo everything, delete those two and this script."
  say ""
}

ask() {
  if [ "$OPT_YES" = 1 ]; then
    say "$1 yes (--yes)"
    return 0
  fi
  printf '%s ' "$1"
  _ans=
  IFS= read -r _ans || _ans=
  case $_ans in [yY] | [yY][eE][sS]) return 0 ;; esac
  return 1
}

DONE=0
OUT=
ARCHIVE=
ARCHIVE_DONE=0
# cleanup_unfinished: delete the report folder unless the report is complete, and a half-written
# archive. Returns 0 if it deleted the report folder. OUT and ARCHIVE are set only once this run
# has created them, so nothing that existed before is ever removed.
cleanup_unfinished() {
  _cu=1
  if [ "$DONE" != 1 ] && [ -n "$OUT" ]; then
    case $OUT in "$H"/bathys-probe-*) if [ -d "$OUT" ] && rm -rf -- "$OUT"; then _cu=0; fi ;; esac
    OUT=
  fi
  if [ -n "$ARCHIVE" ] && [ "$ARCHIVE_DONE" != 1 ]; then
    case $ARCHIVE in "$H"/bathys-probe-*.tar.gz) rm -f -- "$ARCHIVE" ;; esac
    ARCHIVE=
  fi
  return $_cu
}
on_signal() {
  trap '' INT TERM HUP
  if cleanup_unfinished; then
    say ""
    say "Stopped. The unfinished report was deleted; nothing else was changed."
  fi
  exit 130
}
# on_exit also covers an unexpected end (for example a shell error), so an unfinished,
# unredacted report never stays behind.
on_exit() {
  if cleanup_unfinished; then
    say "The probe stopped early. The unfinished report was deleted; nothing else was changed." >&2
  fi
}

main() {
  OPT_YES=0
  OPT_DRY=0
  OPT_ALLOW_ROOT=0
  for _m_a in "$@"; do
    case $_m_a in
      -y | --yes) OPT_YES=1 ;;
      -n | --dry-run) OPT_DRY=1 ;;
      --allow-root) OPT_ALLOW_ROOT=1 ;;
      -h | --help)
        usage
        exit 0
        ;;
      *)
        say "Unknown option: $_m_a" >&2
        usage >&2
        exit 2
        ;;
    esac
  done
  if [ "$OPT_DRY" = 1 ]; then
    dry_run
    exit 0
  fi

  ME_UID=$(id -u 2>/dev/null)
  if [ "$ME_UID" = 0 ] && [ "$OPT_ALLOW_ROOT" != 1 ]; then
    say "Please run this as your normal user, without sudo: sh bathys-probe.sh" >&2
    exit 2
  fi
  case ${HOME:-} in
    '' | /)
      say "HOME is not set to your home folder; nothing was done." >&2
      exit 2
      ;;
  esac
  HOME=${HOME%/}
  H="$R$HOME"
  if [ ! -d "$H" ] || [ ! -w "$H" ]; then
    say "Cannot write to your home folder; nothing was done." >&2
    exit 2
  fi
  U_NAME=${USER:-${LOGNAME:-}}
  [ -n "$U_NAME" ] || U_NAME=$(id -un 2>/dev/null)
  RT=
  [ -n "${XDG_RUNTIME_DIR:-}" ] && RT="$R${XDG_RUNTIME_DIR%/}"
  if [ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ] || { [ -n "$RT" ] && [ -S "$RT/bus" ]; }; then SESSION_BUS=yes; fi
  # Name the session bus explicitly when only its socket is known: without an address, GLib's
  # gdbus may "autolaunch" a new bus daemon, which starts a program and writes to ~/.dbus.
  if [ -z "$R" ] && [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && [ "$SESSION_BUS" = yes ]; then
    case $RT in
      *[!A-Za-z0-9/_.-]*) SESSION_BUS=no ;; # would need D-Bus address escaping; skip the session bus
      *)
        DBUS_SESSION_BUS_ADDRESS="unix:path=$RT/bus"
        export DBUS_SESSION_BUS_ADDRESS
        ;;
    esac
  fi
  SELF=${BATHYS_PROBE_SELF:-$0}
  if [ ! -f "$SELF" ] || [ ! -r "$SELF" ]; then SELF=; fi
  have timeout && timeout -k 1 5 true 2>/dev/null && TIMEOUT_K=1

  TS=$(date -u +%Y%m%dT%H%M%SZ 2>/dev/null || echo now)
  _m_n=1
  while [ -e "$H/bathys-probe-$TS" ] || [ -e "$H/bathys-probe-$TS.tar.gz" ]; do
    _m_n=$((_m_n + 1))
    TS="${TS%-*}-$_m_n"
  done

  if [ "$OPT_YES" != 1 ] && [ ! -t 0 ]; then
    say "This script asks questions. Run it in a terminal, or add --yes." >&2
    exit 2
  fi
  intro
  if ! ask "Start? [y/N]"; then
    say "Nothing was done."
    exit 0
  fi

  trap on_signal INT TERM HUP
  trap on_exit EXIT
  if ! mkdir -- "$H/bathys-probe-$TS" 2>/dev/null; then
    say "Could not create ~/bathys-probe-$TS; nothing was done." >&2
    exit 1
  fi
  OUT="$H/bathys-probe-$TS"
  WORK="$OUT/.work"
  # Create the files first: `exec` is a special built-in, and a failed redirection on it would end
  # the script (on_exit then removes the folder).
  if ! { true >"$OUT/report.json" && true >"$OUT/.body.txt" && true >"$OUT/.head.txt"; } 2>/dev/null; then
    say "Could not write in ~/bathys-probe-$TS (is the disk full?); nothing was kept." >&2
    cleanup_unfinished
    exit 1
  fi
  exec 3>"$OUT/report.json" 4>"$OUT/.body.txt" 5>"$OUT/.head.txt"

  pkg_init
  build_deny
  printf '{' >&3
  _JS=1
  _JI="  "
  j_str schema "$REPORT_SCHEMA"
  j_open probe
  j_str version "$PROBE_VERSION"
  j_str kit v0
  j_str checklist "$CHECKLIST_SCHEMA"
  j_str startedAt "$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null)"
  if [ -n "${BASH_VERSION:-}" ]; then j_str shell "bash $BASH_VERSION"; else
    rd_full "/proc/$$/comm"
    j_strn shell "$_v"
  fi
  j_test fakeRoot [ -n "$R" ]
  j_test asRoot [ "$ME_UID" = 0 ]
  j_bool yesFlag "$OPT_YES"
  j_open tools
  for _m_tl in python3 busctl gdbus systemctl ss unshare bwrap timeout xrandr getconf rpm dpkg-query tar gzip sha256sum; do
    if have "$_m_tl"; then j_bool "$_m_tl" true; else j_bool "$_m_tl" false; fi
  done
  j_close
  j_close

  PSTAT=
  _m_pn=0
  _m_pt=0
  _m_po=$IFS
  IFS=$NL
  set -f
  for _m_pl in $PROBES; do _m_pt=$((_m_pt + 1)); done
  for _m_pl in $PROBES; do
    IFS=$_m_po
    set +f
    _m_pid=${_m_pl%%|*}
    _m_prest=${_m_pl#*|}
    _m_prest=${_m_prest#*|}
    _m_pn=$((_m_pn + 1))
    printf '[%2d/%d] %s\n' "$_m_pn" "$_m_pt" "${_m_prest%%|*}"
    _m_pstart=$(now_s)
    _m_pskip0=$BUDGET_SKIPS
    case $_m_pid in
      device) probe_device ;;
      os) probe_os ;;
      lsm) probe_lsm ;;
      userns) probe_userns ;;
      seccomp) probe_seccomp ;;
      bwrap) probe_bwrap ;;
      cgroup) probe_cgroup ;;
      systemd) probe_systemd ;;
      session) probe_session ;;
      gamescope) probe_gamescope ;;
      steamos-manager) probe_steamos_manager ;;
      services) probe_services ;;
      steam) probe_steam ;;
      steamui) probe_steamui ;;
      decky) probe_decky ;;
      debugflag) probe_debugflag ;;
      tracker) probe_tracker ;;
      power) probe_power ;;
      battery) probe_battery ;;
      display) probe_display ;;
      storage) probe_storage ;;
    esac
    if [ "$BUDGET_SKIPS" -gt "$_m_pskip0" ]; then _m_pst=partial; else _m_pst=ok; fi
    PSTAT="$PSTAT$_m_pid$US$_m_pst$US$(($(now_s) - _m_pstart))$NL"
    IFS=$NL
    set -f
  done
  set +f
  IFS=$_m_po

  pick_profile
  write_summary
  j_aopen probes
  IFS=$NL
  set -f
  for _m_pl in $PSTAT; do
    IFS=$US
    # shellcheck disable=SC2086 # fields separated by \037
    set -- $_m_pl
    IFS=$_m_po
    _m_pc=
    IFS=$NL
    for _m_pq in $PROBES; do
      case $_m_pq in "$1|"*)
        _m_pc=${_m_pq#*|}
        _m_pc=${_m_pc%%|*}
        ;;
      esac
    done
    IFS=$_m_po
    j_open ""
    j_str id "$1"
    j_strs checklist "$(printf '%s' "$_m_pc" | tr ' ' '\n')"
    j_str status "$2"
    j_num seconds "$3"
    j_close
    IFS=$NL
  done
  set +f
  IFS=$_m_po
  j_aclose
  j_num durationSeconds "$(($(now_s) - T0))"
  j_num budgetSkips "$BUDGET_SKIPS"
  j_str privacy "Typed facts only. A redaction pass replaced personal data in every file (counts in redaction.txt)."
  j_end '}'
  printf '\n' >&3
  exec 3>&- 4>&- 5>&-
  {
    cat "$OUT/.head.txt"
    cat "$OUT/.body.txt"
    say ""
    say "End of report. Probing took $(($(now_s) - T0)) s."
  } >"$OUT/report.txt"
  drop "$OUT/.head.txt" "$OUT/.body.txt" "$WORK"
  redact_all
  if have python3; then
    if ! run_t 10 python3 -I -B -c 'import json,sys; json.load(open(sys.argv[1]))' "$OUT/report.json" 2>/dev/null; then
      say "Warning: report.json did not parse as JSON; please send it anyway."
    fi
  fi
  DONE=1

  say ""
  say "==================== Your report (this is everything that would be sent) ===================="
  cat "$OUT/report.txt"
  cat "$OUT/redaction.txt"
  say "=============================================================================================="
  say ""
  if [ "$OPT_YES" != 1 ] && ask "Also show the machine-readable copy (report.json)? [y/N]"; then
    cat "$OUT/report.json"
    say ""
  fi
  say "The report is in ~/bathys-probe-$TS/ (report.txt, report.json, redaction.txt)."
  if ask "Pack it into ~/bathys-probe-$TS.tar.gz to send? [y/N]"; then
    # Only the redacted output files are packed, named one by one. --numeric-owner keeps your
    # login name out of the archive (tar otherwise stores the owner's name with every file).
    _m_pk_list=
    for _m_pk_f in report.json report.txt redaction.txt; do
      [ -f "$OUT/$_m_pk_f" ] && _m_pk_list="$_m_pk_list bathys-probe-$TS/$_m_pk_f"
    done
    if [ -e "$H/bathys-probe-$TS.tar.gz" ] || [ -L "$H/bathys-probe-$TS.tar.gz" ]; then
      say "The file ~/bathys-probe-$TS.tar.gz already exists, so nothing was packed. Send the folder ~/bathys-probe-$TS/ instead."
    elif [ -z "$_m_pk_list" ] || ! have tar || ! have gzip; then
      say "Could not pack it (tar or gzip is missing). Send the folder ~/bathys-probe-$TS/ instead."
    else
      ARCHIVE="$H/bathys-probe-$TS.tar.gz"
      # shellcheck disable=SC2086 # file names without spaces, split on purpose
      if tar --numeric-owner -czf "$ARCHIVE" -C "$H" $_m_pk_list 2>/dev/null; then
        ARCHIVE_DONE=1
        say "Packed: ~/bathys-probe-$TS.tar.gz"
        if have sha256sum; then
          _m_sum=$(sha256sum "$ARCHIVE" 2>/dev/null)
          say "Its SHA-256 checksum: ${_m_sum%% *}"
        fi
        say "Send that file privately (a direct message or e-mail), not in a public issue."
      else
        rm -f -- "$ARCHIVE"
        ARCHIVE=
        say "Could not pack it (tar failed; is the disk full?). Send the folder ~/bathys-probe-$TS/ instead."
      fi
    fi
  else
    say "Nothing packed."
  fi
  say ""
  say "To delete everything this script made:"
  if [ "$ARCHIVE_DONE" = 1 ]; then
    say "  rm -r ~/bathys-probe-$TS ~/bathys-probe-$TS.tar.gz"
  else
    say "  rm -r ~/bathys-probe-$TS"
  fi
  say "It installed nothing else."
  exit 0
}

if [ "${BATHYS_PROBE_LIB:-}" != 1 ]; then
  main "$@"
fi
