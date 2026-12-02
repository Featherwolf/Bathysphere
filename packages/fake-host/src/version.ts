// SPDX-License-Identifier: MIT
/**
 * The Bathysphere release this fake-host stands in for (hostd's `hello.hostVersion`, the
 * workspace version in the repository's Cargo.toml). §5.4's `User-Agent: Bathysphere/<ver>` names
 * this release, not the host API version (`1.1.0`); test/units.test.ts keeps it equal to Cargo.toml.
 */
export const HOST_RELEASE_VERSION = "0.1.0";
