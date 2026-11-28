// SPDX-License-Identifier: GPL-2.0-or-later
#![recursion_limit = "512"]
//! Run the test fake hostd by hand: `cargo run -p bathys-overlay --example fake_hostd -- <BATHYS_HOME>`,
//! then start `bathys-overlay` with the same `BATHYS_HOME`. Lines on stdin push events:
//! `consent`, `dialog`, `hardware`, `openurl`, `modal`, `toast`, `show`, `hide`.

#[path = "../tests/support/fake_hostd.rs"]
mod fake_hostd;

use std::io::BufRead;

use serde_json::json;

fn main() {
    let home = std::env::args().nth(1).expect("usage: fake_hostd <BATHYS_HOME>");
    let f = fake_hostd::FakeHostd::start(std::path::Path::new(&home));
    eprintln!("fake hostd on {}", f.socket.display());
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match line.trim() {
            "consent" => f.push("consent.request", fake_hostd::consent_request("c-manual")),
            "dialog" => f.push("dialog.open", json!({"dialogId": "00000000000000000000000000000001", "plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "kind": "confirm", "title": "Delete this note?", "body": "It cannot be restored.", "ok": "Delete", "destructive": true})),
            "hardware" => f.push("dialog.open", json!({"dialogId": "00000000000000000000000000000002", "plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "kind": "hardware", "knob": "fan", "title": "Let Demo Notes set the fan to Quiet?", "body": "The fan returns to Auto at 90 °C, before sleep and when Demo Notes stops.", "ok": "Allow", "cancel": "Cancel"})),
            "openurl" => f.push("dialog.open", json!({"dialogId": "00000000000000000000000000000003", "plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "kind": "openUrl", "title": "Open this page?", "url": "https://www.example.com/guide?step=2", "domain": "example.com", "confirm": true})),
            "modal" => f.push("modal.open", json!({"plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "modalId": "m:9", "surface": "panel", "id": "main", "inst": 1, "tree": {"type": "panel", "title": "Modal", "children": [{"type": "text", "text": "Hello from a modal"}]}})),
            "toast" => f.push("toast", json!({"plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "title": "Saved", "body": "Your note was saved."})),
            "show" => f.push("overlay.visibility", json!({"shown": true})),
            "hide" => f.push("overlay.visibility", json!({"shown": false})),
            "" => {}
            other => eprintln!("unknown command {other}"),
        }
    }
    // Keep serving after stdin closes.
    loop {
        std::thread::park();
    }
}
