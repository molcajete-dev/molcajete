# @devolutions/iron-remote-desktop-rdp (vendored from master)

A build of IronRDP's RDP package for the web from `molcajete-dev/IronRDP`
`master`, used by the IronRDP sessions of `web/src/session/IronRdpSessionPage.tsx`
instead of the published `0.8.0`.

The published `0.8.0` drops the bytes its connector has read past the end of
the connection sequence. A Windows 11 host often sends its DRDYNVC
Capabilities Request in the same read as the Font Map PDU; with the request
lost and the graphics pipeline offered, the host opens no dynamic channel
and the screen stays black (issue Devolutions/IronRDP#2545). That bug was
fixed upstream in `Devolutions/IronRDP#2324`, and `master` also brings
subsequent web improvements such as WebCodecs H.264 EGFX decoding
(`Devolutions/IronRDP#2551`).

## Source

- Repository: https://github.com/molcajete-dev/IronRDP, branch `master`
- Commit: `e728ab3e9ce26ba4cac3afe57df0b2f368bad760`
- `iron-remote-desktop-rdp.js` SHA-256:
  `dbe3925aba2b3c856507c2ac0ea18941e363b24fa679d7c26116cc41b64fa798`

## Rebuilding

With the Rust toolchain of that repository (`rust-toolchain.toml`), the
`wasm32-unknown-unknown` target and `wasm-pack`:

```sh
git clone https://github.com/molcajete-dev/IronRDP.git
cd IronRDP
git checkout e728ab3e9ce26ba4cac3afe57df0b2f368bad760
cd web-client/iron-remote-desktop-rdp
npm ci
npm run build
cp dist/package.json dist/index.d.ts dist/iron-remote-desktop-rdp.js \
  <molcajete>/web/vendor/iron-remote-desktop-rdp/
```

The build contains Rust crates whose notices are in `THIRD_PARTY_LICENSES.txt`.
Regenerate it from the root of the IronRDP checkout with `cargo-about`, after
setting `targets` to `wasm32-unknown-unknown` in a copy of molcajete's
`about.toml`:

```sh
cargo about generate -m crates/ironrdp-web/Cargo.toml -c <about.toml copy> \
  --fail --locked -o <molcajete>/web/vendor/iron-remote-desktop-rdp/THIRD_PARTY_LICENSES.txt \
  <molcajete>/about.hbs
```

## Removing

Once a published release contains `Devolutions/IronRDP#2324`, depend on it
again in `web/package.json` and delete this directory (GH-156).
