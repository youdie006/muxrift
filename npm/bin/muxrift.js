#!/usr/bin/env node
// Resolve the matching optional dependency. No install scripts are needed.
const { run } = require("./run.js");

const PKGS = {
  "darwin arm64": "@youdie006/muxrift-darwin-arm64",
  "darwin x64": "@youdie006/muxrift-darwin-x64",
  "linux x64": "@youdie006/muxrift-linux-x64",
};

const pkg = PKGS[`${process.platform} ${process.arch}`];
let bin;
try {
  if (pkg) bin = require.resolve(`${pkg}/bin/muxrift`);
} catch {}
if (!bin) {
  console.error(
    `muxrift: no prebuilt binary for ${process.platform} ${process.arch} ` +
      "(prebuilt for macOS arm64/x64 and Linux x64). " +
      "On a supported platform, reinstall with optional dependencies enabled, " +
      "or use `cargo install --git https://github.com/youdie006/muxrift`."
  );
  process.exit(1);
}
run(bin, process.argv.slice(2));
