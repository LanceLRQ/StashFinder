# Third-party sources

[简体中文](third-party.md) | English

M0/M1 is independently implemented. No FindX or goz source code has been copied. They are design research references, not runtime dependencies. Any future source reuse must retain original copyright and license notices per file.

The table lists primary dependencies and development tools. The portable package includes `THIRD-PARTY-NOTICES.txt` with versions, source links and license texts for the Windows x64 desktop's Rust runtime and build dependencies, frontend production dependencies and their transitive dependencies. See `PCRE2.txt` for PCRE2 and `COPYRIGHT-library.html` for the Rust standard library.

Packaging reads licenses from locally installed packages. `alloc-stdlib` shares the repository license with `alloc-no-stdlib`. `selectors` uses the same MPL 2.0 text as `cssparser`. The three WebView2 bindings use the [webview2-rs repository license](https://github.com/wravery/webview2-rs/blob/edc2caf886175ccaebe86078c9cfe1ae2a187328/LICENSE). The x64 loader license and notices come from [Microsoft.Web.WebView2 1.0.3800.47](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47). Packaging checks the static library hash.

| Dependency | Source | License |
|---|---|---|
| Tauri / tauri-build / API / CLI | [tauri-apps/tauri](https://github.com/tauri-apps/tauri) | MIT OR Apache-2.0 |
| windows / windows-core | [microsoft/windows-rs](https://github.com/microsoft/windows-rs) | MIT OR Apache-2.0 |
| windows-service | [mullvad/windows-service-rs](https://github.com/mullvad/windows-service-rs) | MIT OR Apache-2.0 |
| Tokio | [tokio-rs/tokio](https://github.com/tokio-rs/tokio) | MIT |
| futures-util | [rust-lang/futures-rs](https://github.com/rust-lang/futures-rs) | MIT OR Apache-2.0 |
| rusqlite | [rusqlite/rusqlite](https://github.com/rusqlite/rusqlite) | MIT |
| SQLite (bundled) | [sqlite.org](https://sqlite.org/copyright.html) | Public domain |
| serde / serde_json | [serde-rs](https://github.com/serde-rs) | MIT OR Apache-2.0 |
| serde_bytes | [serde-rs/bytes](https://github.com/serde-rs/bytes) | MIT OR Apache-2.0 |
| rmp-serde | [3Hren/msgpack-rust](https://github.com/3Hren/msgpack-rust) | MIT |
| crc32fast | [srijs/rust-crc32fast](https://github.com/srijs/rust-crc32fast) | MIT OR Apache-2.0 |
| anyhow | [dtolnay/anyhow](https://github.com/dtolnay/anyhow) | MIT OR Apache-2.0 |
| tempfile | [Stebalien/tempfile](https://github.com/Stebalien/tempfile) | MIT OR Apache-2.0 |
| png | [image-rs/image-png](https://github.com/image-rs/image-png) | MIT OR Apache-2.0 |
| sha2 | [RustCrypto/hashes](https://github.com/RustCrypto/hashes) | MIT OR Apache-2.0 |
| base64 | [marshallpierce/rust-base64](https://github.com/marshallpierce/rust-base64) | MIT OR Apache-2.0 |
| pcre2 / pcre2-sys | [BurntSushi/rust-pcre2](https://github.com/BurntSushi/rust-pcre2) | Unlicense OR MIT |
| PCRE2 | [PCRE2Project/pcre2](https://github.com/PCRE2Project/pcre2) | BSD-3-Clause |
| chrono | [chronotope/chrono](https://github.com/chronotope/chrono) | MIT OR Apache-2.0 |
| uuid | [uuid-rs/uuid](https://github.com/uuid-rs/uuid) | MIT OR Apache-2.0 |
| React / React DOM | [facebook/react](https://github.com/facebook/react) | MIT |
| TypeScript | [microsoft/TypeScript](https://github.com/microsoft/TypeScript) | Apache-2.0 |
| Vite / React plugin | [vitejs](https://github.com/vitejs) | MIT |
| Vitest | [vitest-dev/vitest](https://github.com/vitest-dev/vitest) | MIT |
| Testing Library React | [testing-library/react-testing-library](https://github.com/testing-library/react-testing-library) | MIT |
| jsdom | [jsdom/jsdom](https://github.com/jsdom/jsdom) | MIT |
| React type definitions | [DefinitelyTyped](https://github.com/DefinitelyTyped/DefinitelyTyped) | MIT |
| Prettier | [prettier/prettier](https://github.com/prettier/prettier) | MIT |

Implementation references include Microsoft's [Shell data transfer](https://learn.microsoft.com/en-us/windows/win32/shell/dragdrop) and [named pipe access control](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights), [Tauri configuration](https://v2.tauri.app/reference/config/), and [SQLite release history](https://sqlite.org/changes.html). Locked dependencies still need periodic checks for fixes and license changes.
