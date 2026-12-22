import "./test-env.mjs";
import assert from "node:assert/strict";
import { cpSync, readFileSync, writeFileSync, readdirSync, mkdirSync, statSync, utimesSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fixtures, executable, repo, run } from "./fixtures.mjs";

function setup() {
  const f = fixtures();
  f.project = join(f.root, "project");
  mkdirSync(f.project);
  cpSync(join(repo, "npm"), join(f.project, "npm"), { recursive: true });
  for (const file of ["Cargo.toml", "README.md", "LICENSE"]) {
    cpSync(join(repo, file), join(f.project, file));
  }
  // The fixture archives are 0.1.0, whatever version the repository is at.
  const cargo = join(f.project, "Cargo.toml");
  writeFileSync(cargo, readFileSync(cargo, "utf8").replace(/^version\s*=\s*"[^"]+"/m, 'version = "0.1.0"'));
  f.env.NPM_LOG = join(f.root, "npm.log");
  // Refuse every operation except packing: tests cannot publish.
  executable(join(f.bin, "npm"), `#!/bin/sh
set -eu
[ "$1" = pack ] || exit 91
printf '%s\\n' "$PWD" >> "$NPM_LOG"
`);
  f.publish = (...args) => run(process.execPath, [join(f.project, "npm/publish.mjs"), ...args], { env: f.env });
  return f;
}
test("dry run builds all three platform packages before packing the wrapper", () => {
  const f = setup();
  const result = f.publish("--dry-run");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /nothing published/);
  const npm = join(f.project, "npm");
  const names = ["muxrift-darwin-arm64", "muxrift-darwin-x64", "muxrift-linux-x64"];
  assert.deepEqual(readdirSync(join(npm, "build")).sort(), [...names, "muxrift"].sort());
  for (const [i, name] of names.entries()) {
    const dir = join(npm, "build", name);
    const manifest = JSON.parse(readFileSync(join(dir, "package.json")));
    assert.equal(manifest.name, `@youdie006/${name}`);
    assert.equal(manifest.version, "0.1.0");
    assert.deepEqual(manifest.os, [i < 2 ? "darwin" : "linux"]);
    assert.deepEqual(manifest.cpu, [i === 0 ? "arm64" : "x64"]);
    assert.equal(readFileSync(join(dir, "bin/muxrift"), "utf8"), '#!/bin/sh\nprintf "muxrift 0.1.0\\n"\n');
  }
  const calls = readFileSync(f.env.NPM_LOG, "utf8").trim().split("\n");
  const wrapper = join(npm, "build", "muxrift");
  assert.deepEqual(calls, [...names.map((name) => join(npm, "build", name)), wrapper]);
  const pkg = JSON.parse(readFileSync(join(wrapper, "package.json")));
  assert.deepEqual(Object.keys(pkg.optionalDependencies), names.map((name) => `@youdie006/${name}`));
  for (const file of pkg.files) {
    const source = ["README.md", "LICENSE"].includes(file) ? join(repo, file) : join(repo, "npm", file);
    assert.deepEqual(readFileSync(join(wrapper, file)), readFileSync(source));
  }
});
test("dry run stages the requested wrapper version without writing npm/package.json", () => {
  const f = setup();
  const manifest = join(f.project, "npm/package.json");
  const oldPkg = JSON.parse(readFileSync(manifest, "utf8"));
  oldPkg.version = "0.0.9";
  oldPkg.optionalDependencies = Object.fromEntries(Object.keys(oldPkg.optionalDependencies).map((name) => [name, "0.0.9"]));
  writeFileSync(manifest, JSON.stringify(oldPkg, null, 4) + "\n");
  utimesSync(manifest, 946684800, 946684800);
  const before = readFileSync(manifest);
  const modified = statSync(manifest).mtimeMs;
  const result = f.publish("0.1.0", "--dry-run");
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readFileSync(manifest), before);
  assert.equal(statSync(manifest).mtimeMs, modified);
  const staged = JSON.parse(readFileSync(join(f.project, "npm/build/muxrift/package.json"), "utf8"));
  assert.equal(staged.version, "0.1.0");
  assert.deepEqual(Object.values(staged.optionalDependencies), ["0.1.0", "0.1.0", "0.1.0"]);
});
test("publisher refuses checksum failures before invoking npm", () => {
  const f = setup();
  writeFileSync(join(f.downloads, "muxrift-v0.1.0-aarch64-apple-darwin.tar.gz.sha256"), "0".repeat(64));
  const result = f.publish("0.1.0", "--dry-run");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /checksum mismatch/);
  assert.ok(!readdirSync(f.root).includes("npm.log"));
});
test("publisher rejects invalid versions before downloading", () => {
  const f = setup();
  const result = f.publish("../bad", "--dry-run");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /expected a release version/);
  assert.ok(!readdirSync(f.root).includes("curl.log"));
});
