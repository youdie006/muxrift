import "./test-env.mjs";
import assert from "node:assert/strict";
import { readFileSync, writeFileSync, existsSync, readdirSync, mkdirSync, symlinkSync, lstatSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fixtures, executable, repo, run } from "./fixtures.mjs";

function setup(os = "Linux", arch = "x86_64") {
  const f = fixtures();
  executable(join(f.bin, "uname"), `#!/bin/sh\ncase "$1" in -s) echo ${os} ;; -m) echo ${arch} ;; esac\n`);
  f.install = (args = [], env = {}) => run("sh", [join(repo, "install.sh"), ...args], { env: { ...f.env, ...env } });
  f.destination = join(process.env.HOME, ".local/bin/muxrift");
  return f;
}
for (const [os, arch, target] of [
  ["Linux", "x86_64", "x86_64-unknown-linux-gnu"],
  ["Darwin", "arm64", "aarch64-apple-darwin"],
  ["Darwin", "x86_64", "x86_64-apple-darwin"],
]) {
  test(`pinned installer selects ${target} and prints PATH advice`, () => {
    const f = setup(os, arch);
    const result = f.install(["0.1.0"]);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, "muxrift 0.1.0\n");
    assert.match(result.stderr, /export PATH=/);
    const urls = readFileSync(f.env.CURL_LOG, "utf8");
    assert.ok(urls.includes(`${target}.tar.gz`));
    assert.doesNotMatch(urls, /releases\/latest/);
    assert.equal(readFileSync(f.destination, "utf8"), '#!/bin/sh\nprintf "muxrift 0.1.0\\n"\n');
  });
}
test("latest installer resolves the version and supports a custom destination", () => {
  const f = setup();
  const dir = join(f.root, "custom ' bin");
  const result = f.install([], { INSTALL_DIR: dir });
  assert.equal(result.status, 0, result.stderr);
  assert.match(readFileSync(f.env.CURL_LOG, "utf8"), /releases\/latest/);
  assert.ok(existsSync(join(dir, "muxrift")));
  const advice = result.stderr.split("export PATH=")[1].trim();
  const quoted = run("sh", ["-c", `export PATH=${advice}; printf '%s' "$PATH"`]);
  assert.equal(quoted.status, 0, quoted.stderr);
  assert.equal(quoted.stdout.split(":")[0], dir);
});
for (const [label, checksum, expected] of [
  ["mismatched", "0".repeat(64), /checksum mismatch/],
  ["malformed", "invalid", /valid SHA-256/],
  ["empty", "", /empty or missing/],
]) {
  test(`${label} checksum keeps the previous installation`, () => {
    const f = setup();
    mkdirSync(join(f.destination, ".."), { recursive: true });
    writeFileSync(f.destination, "prior binary");
    writeFileSync(join(f.downloads, "muxrift-v0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256"), checksum);
    const result = f.install(["v0.1.0"]);
    assert.equal(result.status, 1);
    assert.match(result.stderr, expected);
    assert.equal(readFileSync(f.destination, "utf8"), "prior binary");
    assert.deepEqual(readdirSync(join(f.destination, "..")), ["muxrift"]);
  });
}
test("unsupported platforms refuse before any download", () => {
  const f = setup("Linux", "aarch64");
  const result = f.install();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /unsupported platform/);
  assert.match(result.stderr, /cargo install --git https:\/\/github.com\/youdie006\/muxrift/);
  assert.ok(!existsSync(f.env.CURL_LOG));
  assert.ok(!existsSync(f.destination));
});

for (const kind of ["unrelated program", "non-executable file", "symlink", "dangling symlink", "directory symlink"]) {
  for (const force of [false, true]) {
    test(`${force ? "forced installer replaces" : "installer preserves"} an existing ${kind}`, () => {
      const f = setup();
      const contents = '#!/bin/sh\nprintf "another-program 1.0\\n"\n';
      const target = join(f.root, "dev-target");
      const isLink = kind.includes("symlink");
      mkdirSync(join(f.destination, ".."), { recursive: true });
      if (isLink) {
        if (kind === "symlink") {
          // Even a link to muxrift must be preserved without executing it.
          executable(target, `#!/bin/sh\ntouch "${f.root}/dev-ran"\nprintf "muxrift dev\\n"\n`);
        } else if (kind === "directory symlink") {
          mkdirSync(target);
        }
        symlinkSync(target, f.destination);
      } else if (kind === "unrelated program") {
        executable(f.destination, contents);
      } else {
        writeFileSync(f.destination, contents);
      }
      const result = f.install(["0.1.0"], { MUXRIFT_FORCE: force ? "1" : "0" });
      assert.equal(result.status, force ? 0 : 1, result.stderr);
      if (force) {
        assert.ok(!lstatSync(f.destination).isSymbolicLink());
        assert.equal(run(f.destination, ["--version"]).stdout, "muxrift 0.1.0\n");
      } else {
        assert.ok(result.stderr.includes(f.destination));
        assert.match(result.stderr, /remove it or set MUXRIFT_FORCE=1/);
        assert.equal(lstatSync(f.destination).isSymbolicLink(), isLink);
        if (!isLink) assert.equal(readFileSync(f.destination, "utf8"), contents);
      }
      assert.ok(!existsSync(join(f.root, "dev-ran")), "a dev symlink must never be executed");
      if (kind === "symlink") assert.match(readFileSync(target, "utf8"), /muxrift dev/);
      if (kind === "dangling symlink") assert.ok(!existsSync(target));
      if (kind === "directory symlink") assert.deepEqual(readdirSync(target), []);
      assert.deepEqual(readdirSync(join(f.destination, "..")), ["muxrift"]);
    });
  }
}

test("installer replaces an existing muxrift binary without force", () => {
  const f = setup();
  executable(f.destination, '#!/bin/sh\nprintf "muxrift 0.0.9\\n"\n');
  const result = f.install(["0.1.0"], { MUXRIFT_FORCE: "0" });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(run(f.destination, ["--version"]).stdout, "muxrift 0.1.0\n");
});
