#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Sets up Ubuntu 24.04, on WSL2 or not, for Bathysphere development the way CI does
# (.github/workflows/ci.yml). It uses the checkout it runs in, else clones the repository to
# ~/Bathysphere, and fetches the Decky sources the clean-room check compares against to
# ~/decky-legal. Run it again any time: it skips what is done.
#   curl -fsSL https://raw.githubusercontent.com/Featherwolf/Bathysphere/main/tools/dev-setup.sh | bash
set -euo pipefail
repo=$(git rev-parse --show-toplevel 2>/dev/null || true) legal=~/decky-legal
[ -f "$repo/tools/dev-setup.sh" ] || repo=~/Bathysphere
sudo apt-get update -q
sudo apt-get install -y -q --no-install-recommends ca-certificates curl git gh build-essential python3-pip \
  pkg-config libudev-dev clang llvm lld wasi-libc libclang-rt-18-dev-wasm32 musl-tools \
  bubblewrap strace dbus xvfb xdotool x11-apps x11-utils imagemagick \
  libgl1-mesa-dri libglx-mesa0 libegl1 libxkbcommon-x11-0
# bwrap needs unprivileged user namespaces, which Ubuntu 24.04's AppArmor can refuse.
if [ -e /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
  echo kernel.apparmor_restrict_unprivileged_userns=0 | sudo tee /etc/sysctl.d/60-bathysphere.conf >/dev/null
  sudo sysctl -q -p /etc/sysctl.d/60-bathysphere.conf
fi
# hostd puts each backend in a systemd scope (SPEC §4), so WSL has to boot systemd.
if grep -qi microsoft /proc/version && ! grep -qs '^systemd=true' /etc/wsl.conf; then
  printf '[boot]\nsystemd=true\n' | sudo tee -a /etc/wsl.conf >/dev/null
  echo 'Turned on systemd: when this is done, run "wsl --shutdown" in Windows and open Ubuntu again.'
fi
if ! node -e 'process.exit(parseInt(process.versions.node) < 22 ? 1 : 0)' 2>/dev/null; then
  curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -
  sudo apt-get install -y -q nodejs
fi
command -v rustup >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
export PATH="$HOME/.cargo/bin:$PATH"
[ -d "$repo/.git" ] || git clone -q https://github.com/Featherwolf/Bathysphere "$repo"
cd "$repo"
rustup toolchain install || rustup show
python3 -m pip install --user --break-system-packages -q -r tools/compat-ci/requirements-dev.txt
sudo npm install -g --no-audit --no-fund playwright@1.63.0
playwright install --with-deps chromium
npm ci --no-audit --no-fund
npm run build --workspaces --if-present
# CI's settings for the browser and Chromium tests.
grep -qs BATHYS_CHROMIUM ~/.bashrc || cat >> ~/.bashrc <<'RC'
export NODE_PATH="$(npm root -g)"
export BATHYS_CHROMIUM="$(node -e 'process.stdout.write(require("playwright").chromium.executablePath())')"
export BATHYS_TEST_CHROMIUM="$BATHYS_CHROMIUM"
RC
mkdir -p "$legal"
for r in decky-loader decky-frontend-lib loader-api decky-plugin-template; do
  [ -d "$legal/$r" ] || git clone -q --depth 1 "https://github.com/SteamDeckHomebrew/$r" "$legal/$r"
done
for p in decky-frontend-lib@3.25.0 @decky/ui@4.16.5 @decky/rollup@1.0.2; do
  d=${p#@} && d="$legal/${d//[@\/]/-}"
  [ -d "$d" ] || (mkdir "$d" && cd "$d" && npm pack -q "$p" >/dev/null && tar -xzf ./*.tgz && rm ./*.tgz)
done
echo "Done: $repo. Open a new terminal for the test settings."
echo "Kernel security modules: $(cat /sys/kernel/security/lsm 2>/dev/null || echo unknown). Python backends need landlock."
