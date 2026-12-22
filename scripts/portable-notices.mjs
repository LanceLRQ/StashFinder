// Run from the workspace root after installing the locked dependencies.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";

const output = process.argv[2];
const read = (file) => readFileSync(file, "utf8").replaceAll("\r\n", "\n").trim();
const run = (command, ...args) =>
  execFileSync(command, args, { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 }).trim();
const texts = new Map();
const inventory = [];

function record(name, license, source, files) {
  if (!license || !files.length) throw new Error(`Missing license for ${name}`);
  const references = files.map((file) => {
    const text = read(file);
    if (!text) throw new Error(`Empty notice for ${name}`);
    if (!texts.has(text)) texts.set(text, texts.size + 1);
    return `[${texts.get(text)}]`;
  });
  inventory.push(`${name} | ${license} | ${references.join(" ")} | ${source}`);
}

// Cargo metadata provides source directories. The tree restricts the inventory
// to this binary's normal and build dependencies on the release target.
const target = "x86_64-pc-windows-msvc";
const metadata = JSON.parse(
  run("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target),
);
const packages = new Map(metadata.packages.map((p) => [`${p.name} v${p.version}`, p]));
const tree = run(
  "cargo",
  "tree",
  "--locked",
  "--target",
  target,
  "-p",
  "stashfinder-desktop",
  "--edges",
  "normal,build",
  "--prefix",
  "none",
);
const selected = new Set(tree.split(/\r?\n/).map((line) => line.split(" ", 2).join(" ")));
const crates = Array.from(selected, (key) => packages.get(key)).filter(
  (pkg) => !metadata.workspace_members.includes(pkg.id),
);
const roots = new Map(crates.map((pkg) => [pkg.name, dirname(pkg.manifest_path)]));

// These crates publish their license at the repository root, outside the crate.
const shared = {
  "alloc-stdlib": join(roots.get("alloc-no-stdlib"), "LICENSE"),
  selectors: join(roots.get("cssparser"), "LICENSE"),
  "webview2-com": "docs/licenses/webview2-rs.txt",
  "webview2-com-sys": "docs/licenses/webview2-rs.txt",
  "webview2-com-macros": "docs/licenses/webview2-rs.txt",
};
function licenseFiles(folder) {
  return readdirSync(folder)
    .filter(
      (file) =>
        /^(licen[cs]e|copyright|copying|notice|unlicense)/i.test(file) && !file.endsWith(".spdx"),
    )
    .sort()
    .map((file) => join(folder, file));
}
for (const pkg of crates) {
  const files = licenseFiles(dirname(pkg.manifest_path));
  if (!files.length && shared[pkg.name]) files.push(shared[pkg.name]);
  record(
    `Cargo ${pkg.name} v${pkg.version}`,
    pkg.license,
    `https://crates.io/crates/${pkg.name}/${pkg.version}`,
    files,
  );
}

// Resolve each package from its own directory so pnpm's nested versions survive.
const visited = new Set();
function collectFrontend(manifest, isRoot = false) {
  const pkg = JSON.parse(read(manifest));
  const require = createRequire(manifest);
  if (!isRoot) {
    record(
      `npm ${pkg.name} v${pkg.version}`,
      pkg.license,
      `https://www.npmjs.com/package/${pkg.name}/v/${pkg.version}`,
      licenseFiles(dirname(manifest)),
    );
  }
  for (const name of Object.keys(pkg.dependencies ?? {})) {
    const file = require.resolve(`${name}/package.json`);
    if (visited.has(file)) continue;
    visited.add(file);
    collectFrontend(file);
  }
}
collectFrontend(resolve("ui/package.json"), true);

const loader = readFileSync(join(roots.get("webview2-com-sys"), "x64/WebView2LoaderStatic.lib"));
if (
  createHash("sha256").update(loader).digest("hex") !==
  "89c6b872783b8f6c3cedbff618adb42082d455c615453ae10cfc753f1e8f25d8"
) {
  throw new Error("Review the bundled WebView2 loader version and notices.");
}
record(
  "Microsoft.Web.WebView2 v1.0.3800.47 (x64 loader)",
  "BSD-3-Clause",
  "https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47",
  ["docs/licenses/WebView2-LICENSE.txt", "docs/licenses/WebView2-NOTICE.txt"],
);
const pcre = join(roots.get("pcre2-sys"), "upstream");
const header = read(join(pcre, "include/pcre2.h"));
const major = header.match(/#define PCRE2_MAJOR\s+(\d+)/)[1];
const minor = header.match(/#define PCRE2_MINOR\s+(\d+)/)[1];
const sljit = read(join(pcre, "deps/sljit/sljit_src/sljitLir.h")).match(/^\/\*.*?\*\//s)[0];
const sqlite = read(join(roots.get("libsqlite3-sys"), "sqlite3/sqlite3.h"));
const version = sqlite.match(/#define SQLITE_VERSION\s+"([\d.]+)"/)[1];
inventory.push(
  `PCRE2 v${major}.${minor} | BSD-3-Clause | University of Cambridge | PCRE2.txt | https://www.pcre.org/`,
  `SQLite v${version} | Public domain | https://sqlite.org/copyright.html`,
  `Rust standard library | ${run("rustc", "--version")} | COPYRIGHT-library.html`,
);
const std = join(run("rustc", "--print", "sysroot"), "share/doc/rust/COPYRIGHT-library.html");
copyFileSync(std, join(output, "COPYRIGHT-library.html"));
writeFileSync(
  join(output, "THIRD-PARTY-NOTICES.txt"),
  [
    "StashFinder — 第三方依赖与许可 / Third-party software and licenses",
    "Windows x64 · Cargo 运行与构建依赖 / normal and build dependencies · npm 生产依赖 / production dependencies",
    "组件和版本 | 许可 | 文本编号或文件 | 来源 / Component and version | License | Text or file | Source",
    ...inventory.sort(),
    "\nSLJIT (PCRE2)\n" + sljit,
    ...Array.from(texts, ([body, id]) => `\n[${id}]\n${body}`),
    "",
  ].join("\n"),
);
console.log(
  `Notices: ${crates.length} Cargo packages, ${visited.size} npm packages, ${texts.size} distinct texts.`,
);
