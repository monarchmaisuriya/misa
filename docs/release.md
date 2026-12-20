# Release steps

Run these in order. Stop at the first step that fails, fix the cause, and start again from step 1.

`<version>` below is the `version` in `[workspace.package]` of the root `Cargo.toml`, for example `0.4.15`. `<branch>` is the branch you release from.

## 1. Tests pass in a clean checkout

A clean checkout catches files that exist only on your disk and were never committed.

```sh
git clone --branch <branch> https://github.com/monarchmaisuriya/misa.git /tmp/misa-release
cd /tmp/misa-release
cargo test --workspace --locked
```

Run every later step in this checkout too. The first build downloads ONNX Runtime unless `ORT_LIB_LOCATION` is set (see README, Requirements). Some tests open a server on 127.0.0.1.

## 2. No old project names

```sh
bash scripts/check-names.sh
```

It must print `check-names: ok`.

## 3. Dependency licences are current

```sh
bash scripts/gen-dependency-licences.sh
git diff --exit-code THIRD_PARTY_LICENSES.md
```

The first command rewrites the generated section of `THIRD_PARTY_LICENSES.md` from `Cargo.lock`. It fails if a crate's licence is unknown or not listed in `about.toml`. Never add a licence to `about.toml` just to make this pass: first check that it allows shipping inside an MIT app.

If `git diff` shows changes, the dependencies changed since the last release. Read the diff, look for new licences, and commit the file with the release.

## 4. No known advisories

```sh
bash scripts/check-advisories.sh
```

The script asks the OSV database (https://osv.dev) about every crates.io package in `Cargo.lock`. It sends crate names and versions, nothing else.

- `advisory: <crate> <version> <id>`: open `https://osv.dev/vulnerability/<id>`. Decide whether the affected code is in misa's macOS build, and update the crate (`cargo update -p <crate>`) when a fixed version exists. Then start again from step 1.
- `not checked: ... (not a crates.io package ...)`: git and local path crates. OSV cannot look them up; check their upstream projects by hand.
- `not checked: ... (OSV lookup failed)`: the request failed. Run the script again.

Exit code 0 means no advisory, 1 means at least one advisory, 2 means a lookup failed.

### Known advisories at v1 (OSV scan of Cargo.lock)

These are in the macOS build and were not updated, because each fix needs a network fetch and a rebuild, and two are major upgrades. The version shown is the first fixed one.

| Crate in Cargo.lock | First fixed version |
| --- | --- |
| sqlx 0.7.2 (RUSTSEC-2024-0363) | 0.8.1 (major upgrade) |
| libsqlite3-sys 0.26.0 (RUSTSEC-2026-0459) | 0.39.0 (comes with a newer sqlx and rusqlite) |
| rustls 0.21.12 and 0.23.40 | 0.23.46 |
| rustls-webpki 0.101.7 and 0.103.13 | 0.103.16 |
| serde_json 1.0.149 | 1.0.157 |
| h2 0.4.14 | 0.4.16 |
| tokio 1.52.3 (unsound) | 1.53.3 |
| url 2.5.8 | 2.5.9 |
| crossbeam-epoch 0.9.18 | 0.9.20 |
| anyhow 1.0.102 (unsound) | 1.0.103 |
| event-listener 5.4.1 (unsound) | 5.4.2 |
| rustix 1.1.4 (unsound) | 1.1.6 |
| webpki-roots 0.26.11 | 1.0.10 |

Also flagged as unmaintained, with no fixed version: bincode, chrono, humantime, number_prefix, paste, rustls-pemfile, ttf-parser, unsafe-libyaml, zbus_names, zvariant, zvariant_derive.

## 5. Release build

```sh
cargo build --release --locked
```

## 6. App bundle

```sh
app/build-bundle.sh
```

It writes `target/release/misa.app`, signed with "misa local signing" (README, Signing identity).

## 7. Bundle check

```sh
bash scripts/check-bundle.sh
```

Every line must start with `ok`.

## 8. Commit, tag and push

Run one command at a time and check its result before the next.

```sh
git status
git add THIRD_PARTY_LICENSES.md Cargo.lock
git commit -m "Release <version>"
git tag -a v<version> -m "misa <version>"
git push origin <branch>
git push origin v<version>
```

Add only the files the release changed. `git status` shows them.
