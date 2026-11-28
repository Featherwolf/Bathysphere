#!/bin/sh
# SPDX-License-Identifier: BSD-3-Clause
# Build the dry-run plugin: copy the files into pkg/ and pack a deterministic .bpk (sorted
# entries, mtime 0, uid/gid 0, modes 0644/0755, gzip without name or time), the same bytes on
# every run. Real plugins use `bathys-plugin build` and `bathys-plugin pack`.
set -eu
version=$(node -p 'require("./manifest.json").version')
id=$(node -p 'require("./manifest.json").id')
rm -rf pkg dist
mkdir -p pkg dist
cp manifest.json README.md LICENSE pkg/
cp src/main.js pkg/main.js
if [ "${BATHYS_DRYRUN_NEEDS_NETWORK:-0}" = 1 ]; then
  # Negative test: a build that needs the network must fail in the sandbox.
  node -e 'fetch("https://registry.npmjs.org/").then(() => process.exit(0), () => { console.error("no network"); process.exit(1); })'
fi
(cd pkg && find . -type f | sed 's|^\./||' | LC_ALL=C sort > ../dist/files.txt)
tar --sort=name --format=ustar --mtime=@0 --owner=0 --group=0 --numeric-owner \
  --mode='a=rX,u+w' -C pkg -cf - -T dist/files.txt | gzip -n -9 > "dist/$id-$version.bpk"
rm -f dist/files.txt
echo "packed dist/$id-$version.bpk"
