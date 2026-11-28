#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# sandbox-build.sh <source dir> <out dir>
#   env: BUILD_CMD (from validate-submission.mjs), SUBMISSION_ID, SOURCE_DATE_EPOCH,
#        BATHYS_SANDBOX=docker (CI, default) | bwrap (local dry runs)
#
# Builds a submission in a clean container, in two steps (SUBMITTING.md "Build contract"):
#
#   1. dependencies: `npm ci --ignore-scripts` with network, public registry only (the lockfile
#      was checked by check-lockfile.mjs). No package code runs: lifecycle scripts are off.
#   2. build: BUILD_CMD with `sh -c`, with NO network. Before it, a probe in the same sandbox
#      must find only the loopback interface and fail to connect out; otherwise the build stops.
#
# How the network is off: each step is a new container. `docker run --network none` gives the
# container a network namespace of its own that holds only `lo`: no interface, route or DNS to
# anything outside, so nothing reaches the internet, the runner, the docker host or the cloud
# metadata address. bwrap --unshare-net does the same without docker. Both steps also run as the
# runner's unprivileged uid with every capability dropped, no-new-privileges, a read-only root
# file system (only /src and a tmpfs /tmp are writable), pid/memory/cpu limits and a timeout, and
# with no environment from the job: no token, no secret, no runner variables.
#
# Afterwards exactly one regular .bpk file must exist in the tree (outside node_modules/). It is
# copied to <out>/package.bpk; <out>/build.json records what was built and how; the complete build
# log is <out>/build.log. Build output never goes to the job log as it is (it could hold workflow
# commands); on failure the tail is printed with every line prefixed.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"
load_pins

[ $# -eq 2 ] || die "usage: sandbox-build.sh <source dir> <out dir>"
src="$(cd "$1" && pwd)"
mkdir -p "$2"
out="$(cd "$2" && pwd)"
: "${BUILD_CMD:?BUILD_CMD is not set}"
: "${SUBMISSION_ID:?SUBMISSION_ID is not set}"
: "${SOURCE_DATE_EPOCH:?SOURCE_DATE_EPOCH is not set}"
sandbox="${BATHYS_SANDBOX:-docker}"
deps_timeout="${BATHYS_DEPS_TIMEOUT:-900}"
build_timeout="${BATHYS_BUILD_TIMEOUT:-1800}"
logf="$out/build.log"
: >"$logf"

containers=()
cleanup() {
  local c
  for c in "${containers[@]}"; do docker rm -f "$c" >/dev/null 2>&1 || true; done
}
trap cleanup EXIT

# The environment of every sandboxed step: nothing from the job.
sandbox_env=(
  "HOME=/tmp/home"
  "CI=true"
  "LANG=C.UTF-8"
  "TZ=UTC"
  "SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH"
  "BATHYS_SUBMISSION_ID=$SUBMISSION_ID"
  "npm_config_cache=/tmp/home/.npm"
  "npm_config_ignore_scripts=true"
  "npm_config_registry=$NPM_REGISTRY"
  "npm_config_audit=false"
  "npm_config_fund=false"
  "npm_config_update_notifier=false"
  # No user or global npm configuration: these files do not exist in the sandbox.
  "npm_config_userconfig=/tmp/home/no-user-npmrc"
  "npm_config_globalconfig=/tmp/home/no-global-npmrc"
)

# run_sandboxed <on|off> <timeout s> <argv...>
run_sandboxed() {
  local net="$1" secs="$2"
  shift 2
  case "$sandbox" in
    docker)
      need docker
      local name="bathys-build-$$-${#containers[@]}" e envflags=() netmode=none
      [ "$net" = on ] && netmode=bridge
      for e in "${sandbox_env[@]}"; do envflags+=(--env "$e"); done
      containers+=("$name")
      timeout -k 15 "$secs" docker run --rm --name "$name" --pull never \
        --network "$netmode" \
        --user "$(id -u):$(id -g)" \
        --cap-drop ALL --security-opt no-new-privileges \
        --read-only --tmpfs /tmp:rw,nosuid,nodev,exec,size=4g \
        --pids-limit 2048 --memory 6g --memory-swap 6g --cpus 2 \
        --ulimit nofile=8192:8192 \
        --volume "$src:/src:rw" --workdir /src \
        "${envflags[@]}" \
        --entrypoint "" "$BUILD_IMAGE" "$@"
      ;;
    bwrap)
      need bwrap
      local node_bin node_prefix d args=() e
      node_bin="$(readlink -f "$(command -v node)")"
      node_prefix="$(dirname "$(dirname "$node_bin")")"
      args=(--die-with-parent --new-session --unshare-user-try --unshare-pid --unshare-ipc
        --unshare-uts --unshare-cgroup-try --ro-bind /usr /usr)
      for d in /bin /sbin /lib /lib64; do
        if [ -L "$d" ]; then args+=(--symlink "$(readlink "$d")" "$d"); elif [ -d "$d" ]; then args+=(--ro-bind "$d" "$d"); fi
      done
      for d in /etc/ssl /etc/ca-certificates /etc/passwd /etc/group /etc/nsswitch.conf /etc/hosts /etc/resolv.conf; do
        args+=(--ro-bind-try "$d" "$d")
      done
      case "$node_prefix" in /usr | /usr/*) ;; *) args+=(--ro-bind "$node_prefix" "$node_prefix") ;; esac
      args+=(--bind "$src" /src --chdir /src --tmpfs /tmp --proc /proc --dev /dev --clearenv
        --setenv PATH "$node_prefix/bin:/usr/local/bin:/usr/bin:/bin")
      for e in "${sandbox_env[@]}"; do args+=(--setenv "${e%%=*}" "${e#*=}"); done
      if [ "$net" = on ]; then
        args+=(--share-net)
        # Local only: let the dependency step use this machine's HTTPS proxy and its CA.
        for e in HTTPS_PROXY https_proxy NO_PROXY no_proxy NODE_EXTRA_CA_CERTS; do
          if [ -n "${!e:-}" ]; then args+=(--setenv "$e" "${!e}"); fi
        done
        if [ -n "${NODE_EXTRA_CA_CERTS:-}" ] && [ -f "$NODE_EXTRA_CA_CERTS" ]; then
          args+=(--ro-bind "$NODE_EXTRA_CA_CERTS" "$NODE_EXTRA_CA_CERTS")
        fi
      else
        args+=(--unshare-net)
      fi
      timeout -k 15 "$secs" bwrap "${args[@]}" -- "$@"
      ;;
    *) die "BATHYS_SANDBOX must be docker or bwrap" ;;
  esac
}

# Show the end of the build log with every line prefixed, so no line can be a workflow command.
show_tail() {
  log "---- last lines of the build log (full log: build.log in the artifact) ----"
  tail -n "${1:-60}" "$logf" | sed 's/^/  | /' >&2
}

step() { printf '\n==== %s ====\n' "$*" >>"$logf"; }

if [ "$sandbox" = docker ]; then
  # The digest in BUILD_IMAGE is what docker verifies; nothing is pulled later (--pull never). A
  # registry that rate-limits (Docker Hub answers 429) gets two more tries; README "Pins" says how
  # to serve the same digest from ghcr.io instead.
  if ! docker image inspect "$BUILD_IMAGE" >/dev/null 2>&1; then
    for wait in 15 45 0; do
      docker pull -q "$BUILD_IMAGE" >>"$logf" 2>&1 && break
      [ "$wait" -gt 0 ] || { show_tail 20; die "could not pull $BUILD_IMAGE"; }
      log "pulling $BUILD_IMAGE failed; trying again in $wait s"
      sleep "$wait"
    done
  fi
  docker image inspect "$BUILD_IMAGE" >/dev/null 2>&1 || die "$BUILD_IMAGE is not available"
fi

# 1. Dependencies, with network, no scripts.
if [ -e "$src/package.json" ]; then
  step "npm ci --ignore-scripts (network on, lifecycle scripts off)"
  if ! run_sandboxed on "$deps_timeout" npm ci --ignore-scripts --no-audit --no-fund --registry="$NPM_REGISTRY" >>"$logf" 2>&1; then
    show_tail
    die "npm ci failed"
  fi
fi

# 2a. Prove the build sandbox is offline.
probe='const fs=require("fs");
const ifs=fs.readFileSync("/proc/net/dev","utf8").split("\n").slice(2).map(l=>l.split(":")[0].trim()).filter(Boolean);
if(ifs.some(i=>i!=="lo")){console.log("interfaces: "+ifs.join(","));process.exit(3);}
const s=require("net").connect({host:"1.1.1.1",port:443});
s.setTimeout(3000);
s.on("connect",()=>{console.log("connected");process.exit(4);});
s.on("error",()=>{console.log("offline");process.exit(0);});
s.on("timeout",()=>{console.log("timeout");process.exit(5);});'
step "network probe (must be offline)"
probe_out="$(run_sandboxed off 60 node -e "$probe" 2>&1)" || true
printf '%s\n' "$probe_out" >>"$logf"
if [ "$probe_out" != offline ]; then
  probe_out="${probe_out//[^A-Za-z0-9 ,:._-]/?}"
  die "the build sandbox is not offline (probe said: ${probe_out:0:80}); refusing to build"
fi

# 2b. The build, without network.
step "build: sh -c <build.cmd> (network off)"
printf '%s\n' "$BUILD_CMD" >>"$logf"
if ! run_sandboxed off "$build_timeout" sh -c "$BUILD_CMD" >>"$logf" 2>&1; then
  show_tail
  die "the build command failed"
fi

# 3. Exactly one regular .bpk in the tree.
mapfile -d '' all < <(find "$src" \( -name node_modules -o -name .git \) -prune -o -name '*.bpk' -print0)
mapfile -d '' files < <(find "$src" \( -name node_modules -o -name .git \) -prune -o -name '*.bpk' -type f -print0)
[ "${#all[@]}" -eq "${#files[@]}" ] || die "a .bpk in the build tree is not a regular file"
[ "${#files[@]}" -eq 1 ] || die "the build must leave exactly one .bpk file in the work tree (found ${#files[@]})"
bytes="$(stat -c %s -- "${files[0]}")"
[ "$bytes" -le $((50 * 1024 * 1024)) ] || die "the .bpk is larger than 50 MiB"
cp -- "${files[0]}" "$out/package.bpk"
chmod 0644 "$out/package.bpk"
rel="${files[0]#"$src"/}"
sha="$(sha256_file "$out/package.bpk")"

image="$BUILD_IMAGE"
[ "$sandbox" = bwrap ] && image="bwrap:$(node --version)"
jq -n --arg id "$SUBMISSION_ID" --arg cmd "$BUILD_CMD" --arg image "$image" --arg sandbox "$sandbox" \
  --arg path "$rel" --arg sha "$sha" --argjson bytes "$bytes" --argjson epoch "$SOURCE_DATE_EPOCH" \
  --arg repo "${SOURCE_REPO:-}" --arg commit "${SOURCE_COMMIT:-}" --arg subsha "${SUBMISSION_SHA256:-}" \
  '{schema: "bathys-catalog-ci/build@1", id: $id, sourceRepo: $repo, sourceCommit: $commit,
    submissionSha256: $subsha, cmd: $cmd, image: $image, sandbox: $sandbox, sourceDateEpoch: $epoch,
    bpkPath: $path, bpkSha256: $sha, bpkBytes: $bytes}' >"$out/build.json"
log "built $SUBMISSION_ID: package.bpk sha256 $sha ($bytes bytes)"
