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

- `advisory: <crate> <version> <id>`: open `https://osv.dev/vulnerability/<id>`. Decide whether the affected code is in Misa's macOS build, and update the crate (`cargo update -p <crate>`) when a fixed version exists. Then start again from step 1.
- `not checked: ... (not a crates.io package ...)`: git and local path crates. OSV cannot look them up; check their upstream projects by hand.
- `not checked: ... (OSV lookup failed)`: the request failed. Run the script again.

Exit code 0 means no advisory, 1 means at least one advisory, 2 means a lookup failed.

### Known advisories (OSV scan of Cargo.lock)

Each flagged crate below has no fixed version that Misa can move to. Misa's own dependencies are already on their newest releases; the flagged crate sits further down, in a library Misa needs.

| Flagged crate | Pulled in by | In the macOS app? | Why it stays |
| --- | --- | --- | --- |
| chrono (RUSTSEC-2026-0543, unmaintained) | uiautomation 0.16.1 in `misa-core` and `misa-screen` | no, Windows only | Misa's own crates use `crates/misa-time` instead, which keeps chrono's stored, JSON and text forms. uiautomation 0.26.0 no longer needs chrono, but moving to it changes Windows-only code that can't be built or tested on macOS. |
| paste ([RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436.html), unmaintained) | rav1e through ravif and image | build-time procedural macro | The desktop dependency dioxus-desktop enables the default image formats, including AVIF. Check with `cargo tree --locked --target aarch64-apple-darwin -e features -i image` and `cargo tree --locked --target aarch64-apple-darwin -e normal,build -i paste`. There is no patched paste version. |
| quick-xml 0.39.4 (RUSTSEC-2026-0194, -0195) | zbus_xml through atspi | no, Linux only | atspi 0.30.0, the newest, keeps the same chain. The faults need crafted XML; atspi parses fixed D-Bus interface files. |
| zbus_names, zvariant, zvariant_derive (RUSTSEC-2026-0370 to -0372, unmaintained) | zbus 5 through atspi | no, Linux only | atspi 0.30.0, the newest, still needs zbus 5. |
| tao 0.34.8 (RUSTSEC-2026-0717, unsound) | dioxus-desktop 0.7.10, the window's library | yes, but the faulty code is not: the advisory lists Linux and the BSDs only | The fault is an unchecked X11 display pointer. The fix is in tao 0.37.2, and dioxus-desktop 0.7.10, the newest stable, asks for tao 0.34. Move when Dioxus does. |
| glib 0.18.5 (RUSTSEC-2024-0429, GHSA-wrw7-89jp-8q8g), proc-macro-error 1.0.4 (RUSTSEC-2024-0370, unmaintained) | gtk 0.18, which wry and tao use to draw windows on Linux | no, Linux only | wry 0.53.5 and tao 0.34.8 still need gtk 0.18. |
| fxhash 0.2.1 (RUSTSEC-2025-0057, unmaintained), rand 0.7.3 (RUSTSEC-2026-0097, GHSA-cq8v-f236-94qc) | selectors and phf_generator, through wry's HTML parser | no, Linux and Android only | `cargo tree --target aarch64-apple-darwin -i fxhash` prints nothing. |

The other lines the script prints are `not checked` lines for crates that live in this repository or come from git.

One crate that a dependency asks for is replaced by a small copy in this repository, through `[patch.crates-io]` in `Cargo.toml`: `crates/compat-humantime` (for console-subscriber in the developer build). Misa's own crates use `crates/misa-time` for dates and times in place of chrono. Both keep the old crate's answers for every input.

## 5. Release build

```sh
cargo build --release --locked
```

## 6. App bundle

```sh
app/build-bundle.sh
```

It writes `target/release/Misa.app`, signed with "misa local signing" (README, Signing identity).

## 7. Bundle check

```sh
bash scripts/check-bundle.sh
```

Every line must start with `ok`.

```sh
bash scripts/check-recorder-deps.sh
```

It must print `check-recorder-deps: ok`: the recorder does not depend on the window library.

## 8. Data is encrypted after install

Before replacing a build, follow [Preserve goals and conversations](../README.md#preserve-goals-and-conversations). Database-only backup cannot recover the chats folder. Verify the release with a synthetic keyed profile before touching a real installation. Reopen ordinary and goal chats, confirm private memory stays scoped and check that the previous reader skips reserved goal ids. Do not edit new records with an older build.

Install the build, let Misa start once, and wait until `misa doctor` says "files not yet encrypted: none". Then run:

```sh
bash scripts/check-encrypted.sh
```

It must print `plain databases: 0` and `unsealed files: 0`, and exit 0. It prints counts only, never file names. `misa doctor` must also show "data key: in the login keychain" and "database: encrypted".

## 9. Commit, tag and push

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
