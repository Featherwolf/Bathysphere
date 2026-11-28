// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// fetch / fetchNoCors -> host.net.fetch (permission network; https only, hosts in manifest `network`,
// no redirects followed, SPEC §5.4).
import { host, type FetchInit } from "@bathysphere/sdk";
import { features } from "../compat";

features.fetch = (url, init) => host.net.fetch(url, init as FetchInit | undefined);
