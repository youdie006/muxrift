import "./test-env.mjs";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const pkg = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));
test("every module the launcher requires is published", () => {
  const seen = new Set();
  const queue = [pkg.bin.muxrift];
  while (queue.length) {
    const file = queue.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    assert.ok(pkg.files.includes(file), `${file} is required but absent from files`);
    const source = readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
    for (const [, rel] of source.matchAll(/require\("\.\/([^"]+)"\)/g)) {
      queue.push(file.replace(/[^/]+$/, rel));
    }
  }
  assert.ok(seen.has("bin/run.js") && seen.has("bin/exit.js"));
});
test("package version follows Cargo and only the three supported platforms are listed", () => {
  const cargo = readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8");
  assert.equal(pkg.version, cargo.match(/^version\s*=\s*"([^"]+)"/m)[1]);
  assert.equal(pkg.name, "@youdie006/muxrift");
  assert.deepEqual(pkg.os, ["darwin", "linux"]);
  assert.deepEqual(pkg.optionalDependencies, {
    "@youdie006/muxrift-darwin-arm64": pkg.version,
    "@youdie006/muxrift-darwin-x64": pkg.version,
    "@youdie006/muxrift-linux-x64": pkg.version,
  });
  assert.equal(pkg.scripts, undefined, "installing the wrapper runs no scripts");
});
