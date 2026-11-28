// SPDX-License-Identifier: GPL-2.0-or-later
//! The smoke test: a host starts under `BATHYS_HOME`, a client says hello over the unix socket,
//! and `plugins.list` is empty.

mod harness;

use bathys_hostd::types::ClientKind;
use harness::Harness;
use serde_json::json;

#[tokio::test]
async fn hello_then_plugins_list_is_empty() {
    let h = Harness::start().await;
    let mut c = h.connect_raw().await;
    let hello = c.hello(ClientKind::Cli).await.expect("hello");
    assert_eq!(hello.api, bathys_proto::HOST_API_VERSION_STR);
    assert!(hello.trusted, "the CLI on the unix socket with our uid is trusted");
    let list = c.request("plugins.list", json!({})).await.expect("plugins.list");
    assert_eq!(list, json!([]));
    h.shutdown().await;
}
