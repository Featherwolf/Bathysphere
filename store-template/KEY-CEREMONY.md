<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Key ceremony

The catalog's trust starts at its root metadata, signed by **3 of 5 offline root keys** (SPEC
§9.1). Each root key is created on a hardware token and never leaves it. Every client pins the
first root (`metadata/1.root.json`, shipped with hostd as `share/bathysphere/root.json`), and
follows later roots only when they carry 3 signatures of the root keys they already trust.

| Role | Keys | Where | Signs | Expires (bathys-catalog default) |
|---|---|---|---|---|
| root | 5, threshold 3 | offline, one hardware token per holder | root.json: which keys every role has | 365 days |
| targets | 1 | GitHub environment `release` | targets.json: index files, icons, the `plugins` delegation | 90 days |
| plugins (delegation of `packages/*`) | 1 | GitHub environment `release` | plugins.json: every package and its custom metadata | 90 days |
| snapshot | 1 | environments `online` and `release` | snapshot.json | 7 days |
| timestamp | 1 | environments `online` and `release` | timestamp.json | 1 day |

Everything here was run end to end by `dry-run.sh`, with software keys standing in for the tokens
(one signer goes through the token path: extract, raw Ed25519 signature, wrap).

## People and equipment

- **Five root key holders**, ideally five people in different places. One person must never hold
  three tokens, because three tokens can sign any root.
- **A ceremony lead** (a maintainer) who runs the bathys-catalog commands and keeps the record.
- **Hardware tokens** that sign Ed25519 (PureEdDSA over the whole message) through PKCS#11. For
  example: YubiKey 5 with firmware 5.7 or later (PIV, through Yubico's `libykcs11`), or Nitrokey 3.
  Each holder sets their own PIN, and touch is required for every signature.
- **An offline machine** for each signing: a live USB with networking off. It needs
  `bathys-catalog` built at the pinned Bathysphere commit (two people compare its sha256), Node 22
  for `ci/make-signature.mjs` from this repository, OpenSC (`pkcs11-tool`) and openssl.

There are no backups of root keys: the 3-of-5 threshold is the backup. Keep at least four tokens
usable at all times (see "A root key is lost").

## 1. Create the keys

Each holder, on the offline machine, creates a key on their token and exports **only the public
key**. With a YubiKey (PIV slot 9c):

```
ykman piv keys generate --algorithm ED25519 --pin-policy ALWAYS --touch-policy ALWAYS 9c root-N.pub.pem
```

With another PKCS#11 token (OpenSC 0.25 or later; the key type's name differs between versions
and tokens, so check `pkcs11-tool --help` and the token's documentation):

```
pkcs11-tool --module <token module> --login --keypairgen --key-type EC:edwards25519 --id 01 --label bathysphere-root-N
pkcs11-tool --module <token module> --read-object --type pubkey --id 01 --output-file root-N.pub.der
openssl pkey -pubin -inform DER -in root-N.pub.der -out root-N.pub.pem
```

`root-N.pub.pem` must be an Ed25519 `PUBLIC KEY` PEM (`openssl pkey -pubin -in root-N.pub.pem
-text -noout` says `ED25519 Public-Key`). The holder reads its sha256 aloud to the lead.

The lead creates the online keys on an offline machine. These keys go into GitHub, so they are
software keys:

```
for r in targets plugins snapshot timestamp; do
  openssl genpkey -algorithm ed25519 -out $r.pem
  openssl pkey -in $r.pem -pubout -out $r.pub.pem
done
```

## 2. Create the repository with an unsigned root

```
bathys-catalog init catalog --ceremony \
  --root-key root-1.pub.pem --root-key root-2.pub.pem --root-key root-3.pub.pem \
  --root-key root-4.pub.pem --root-key root-5.pub.pem \
  --targets-key targets.pub.pem --plugins-key plugins.pub.pem \
  --snapshot-key snapshot.pub.pem --timestamp-key timestamp.pub.pem \
  --request root-1.req.json
```

Nothing is published yet. `staged/root.json` holds the unsigned root, and `root-1.req.json` is the
signing request: the exact bytes to sign, their `sha256`, the key ids allowed to sign, and a
`readable` copy of the root. The lead reads the request's `sha256` aloud and every holder writes it
down.

## 3. Sign (each holder, on the offline machine)

1. Read `readable` in the request. Check the five root keys (your own key id among them), the
   threshold of 3, the online keys and the expiry.
2. Extract the bytes and compare their sha256 with the value read out:
   ```
   node ci/make-signature.mjs extract root-1.req.json canonical.bin
   ```
3. Sign them on the token with plain Ed25519 (no pre-hash). The result is 64 raw bytes:
   ```
   pkcs11-tool --module <token module> --login --sign --mechanism EDDSA --id <key id> \
     --input-file canonical.bin --output-file sig.bin
   ```
   (With a YubiKey and `libykcs11`, slot 9c is object id 02.)
4. Wrap the signature into the file bathys-catalog attaches. This checks that the signature
   verifies with your public key and that the key is one the request is for, so a wrong
   mechanism or a wrong token is caught here:
   ```
   node ci/make-signature.mjs wrap root-1.req.json sig.bin root-N.pub.pem sig-N.json
   ```

A holder whose key is a software key (tests only) runs `bathys-catalog sign --request
root-1.req.json --key root-N.pem --out sig-N.json` instead. `sig-N.json` contains no secret.

## 4. Publish the root, then the first metadata

```
bathys-catalog sign catalog --root-signature sig-1.json --root-signature sig-3.json --root-signature sig-5.json
mkdir online && cp targets.pem plugins.pem snapshot.pem timestamp.pem online/
bathys-catalog sign catalog --keys online
bathys-catalog verify catalog --root catalog/metadata/1.root.json
```

Fewer than 3 valid signatures publish nothing ("waiting for more"). With 3, `metadata/1.root.json`
and `metadata/root.json` are written. Then the first targets, plugins, snapshot and timestamp are
signed.

Next:

1. Store the online keys as environment secrets (README "Keys and environments"):
   `TUF_TARGETS_KEY`, `TUF_PLUGINS_KEY`, `TUF_SNAPSHOT_KEY` and `TUF_TIMESTAMP_KEY` in `release`,
   and `TUF_SNAPSHOT_KEY` and `TUF_TIMESTAMP_KEY` in `online`. Then destroy the files
   (`shred -u *.pem`), keeping only the `.pub.pem` files.
2. Create the `published` branch from the repository directory, and push it as a maintainer:
   ```
   cd catalog && git init && git checkout --orphan published && git add -A
   git commit -m "Key ceremony: root v1" && git remote add origin <this repository> && git push origin published
   ```
3. Open a pull request that sets `CATALOG_ROOT_SHA256` in `ci/pins.env` to the sha256 of
   `metadata/1.root.json`, the value in the ceremony record. Until it is merged, no job signs
   anything (`ci/check-published.mjs` refuses).
4. Run deploy.yml, and timestamp.yml once.
5. Send `metadata/1.root.json` to the Bathysphere release as `share/bathysphere/root.json`, with
   its sha256 in the ceremony record.

## The record

Keep a signed record in the repository (for example `ceremonies/YYYY-MM-DD.md` on `main`). It
lists the date, the people present, each root key's key id and holder (no PINs), the online keys'
key ids, the sha256 of the request and of the published root, and the pinned Bathysphere commit
and bathys-catalog sha256.

## Renewing the root (every year)

The root expires after 365 days, and timestamp.yml's expiry alarm starts 60 days before. Renewal
is a ceremony with the same keys:

```
bathys-catalog sign catalog --stage-root --request root-N.req.json
```

This stages version N+1 and writes its request. Holders sign as in step 3. Ask all five, so that
every token is proven to work once a year. Attach the signatures as in step 4. A new root must be
signed by 3 of its own keys and 3 of the current root's keys (TUF 5.3.4). With the same keys, the
same three signatures do both. Commit the result to `published` and run deploy.yml.

## Rotating keys

| What | How |
|---|---|
| a root key (holder leaves, token replaced) | `sign --stage-root --request … --root-key` five times with the new set, signed by 3 keys of the new set and 3 of the current set |
| the targets key | `sign --stage-root --request … --targets-key new.pub.pem`; after attaching, before pushing, `bathys-catalog sign catalog --keys <dir with the new targets key and the online keys> --role targets`; replace `TUF_TARGETS_KEY` in `release` |
| the snapshot or timestamp key | `sign --stage-root --request … --snapshot-key …` / `--timestamp-key …`; after attaching, **before pushing**, re-sign that role with the new key (`bathys-catalog sign catalog --keys <dir> --role timestamp`), so the published timestamp is always signed by the key the root names; replace the secret in `online` and `release` |
| the plugins delegation key | no root change: put the new private key in `release` as `TUF_PLUGINS_KEY`, then run release.yml with mode `rotate-plugins`. It names the new key as the delegation's key in `bathys-catalog.json`, and re-signs targets with the targets key and plugins.json with the new key. Until that run, publishing fails closed |

After a snapshot or timestamp key rotation, clients drop their version floors for those roles
(TUF 5.3.11). bathys-store does that.

## A root key is lost or stolen

- **One or two keys lost** (token broken, holder unreachable): stage a root that replaces them,
  and sign it with three of the remaining keys. Those three count for both the new and the current
  root. Do it soon, because while two keys are lost, losing one more ends the ability to update
  the root. `dry-run.sh` runs this: key 4 is lost and replaced by key 6, keys 1 to 3 sign, and a
  client pinned to root v1 follows the chain to v2.
- **A key stolen** (a token and its PIN): one key cannot sign anything alone. Rotate it out as
  above, the same day, and say so publicly. If two keys may be compromised, rotate both at once and
  look for unexpected roots (`metadata/N.root.json` on the hosting target that is not in the
  `published` history).
- **Three or more keys lost**: no new root can be signed. The catalog keeps working until the root
  expires, then clients refuse it. Recovery is a new key ceremony with a new first root, shipped to
  users in a hostd release. Users who do not update lose the catalog. Avoid this: renew every year
  with all five, and replace a lost key at once.
- **An online key leaked** (a GitHub secret exposed): the timestamp or snapshot key lets an
  attacker who also controls the hosting delay updates, but not add or change packages. The targets
  or plugins key lets them sign packages, but clients would still need to be served them. Rotate as
  in the table, and revoke anything signed without a matching commit on `published`.
