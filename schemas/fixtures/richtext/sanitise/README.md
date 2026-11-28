<!-- SPDX-License-Identifier: MIT -->
# richText sanitiser fixtures (§6.4)

Each case is one plugin input, `<case>.html`, `<case>.bbcode` or `<case>.md` (the `richText`
`format`), and `<case>.doc.json`, the `doc` hostd delivers for it with the media rules in
`media.json`. hostd's sanitiser (`crates/bathys-hostd/src/supervisor/richtext.rs`) and every
renderer are tested against them.

The `.doc.json` files were written by hostd's bless mode and then reviewed by hand:

```sh
BATHYS_BLESS=1 cargo test -p bathys-hostd --lib supervisor::richtext::tests::shared_sanitise_fixtures
```

Bless only after a reviewed change to the sanitiser, and review the diff of every `.doc.json`.
