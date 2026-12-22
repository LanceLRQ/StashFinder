# 第三方来源

简体中文 | [English](third-party.en.md)

M0/M1 代码独立实现，未复制 FindX 或 goz 源码。两者是设计调研参考，不作为运行依赖。后续若引入源码，需逐文件保留原版权与许可声明。

下表列出主要依赖和开发工具。便携包内的 `THIRD-PARTY-NOTICES.txt` 按版本列出 Windows x64 桌面程序的 Rust 运行与构建依赖、前端生产依赖及其传递依赖，附源码链接和对应许可文本。PCRE2 和 Rust 标准库的许可分别见包内 `PCRE2.txt` 和 `COPYRIGHT-library.html`。

打包时使用本地依赖中的许可文件。`alloc-stdlib` 沿用同一仓库的 `alloc-no-stdlib` 许可，`selectors` 使用与 `cssparser` 相同的 MPL 2.0 文本。三个 WebView2 绑定包使用 [webview2-rs 仓库许可](https://github.com/wravery/webview2-rs/blob/edc2caf886175ccaebe86078c9cfe1ae2a187328/LICENSE)。x64 加载器的许可和声明取自 [Microsoft.Web.WebView2 1.0.3800.47](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47)，打包脚本会核对静态库摘要。

| 依赖 | 来源 | 许可 |
|---|---|---|
| Tauri / tauri-build / API / CLI | [tauri-apps/tauri](https://github.com/tauri-apps/tauri) | MIT OR Apache-2.0 |
| windows / windows-core | [microsoft/windows-rs](https://github.com/microsoft/windows-rs) | MIT OR Apache-2.0 |
| windows-service | [mullvad/windows-service-rs](https://github.com/mullvad/windows-service-rs) | MIT OR Apache-2.0 |
| Tokio | [tokio-rs/tokio](https://github.com/tokio-rs/tokio) | MIT |
| futures-util | [rust-lang/futures-rs](https://github.com/rust-lang/futures-rs) | MIT OR Apache-2.0 |
| rusqlite | [rusqlite/rusqlite](https://github.com/rusqlite/rusqlite) | MIT |
| SQLite（bundled） | [sqlite.org](https://sqlite.org/copyright.html) | Public domain |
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
| React 类型定义 | [DefinitelyTyped](https://github.com/DefinitelyTyped/DefinitelyTyped) | MIT |
| Prettier | [prettier/prettier](https://github.com/prettier/prettier) | MIT |

实现依据包括 Microsoft 的 [Shell 数据传输](https://learn.microsoft.com/en-us/windows/win32/shell/dragdrop)与[命名管道访问控制](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)、[Tauri 配置](https://v2.tauri.app/reference/config/)和 [SQLite 发布记录](https://sqlite.org/changes.html)。依赖锁定后仍需按发布节奏检查修复与许可变化。
