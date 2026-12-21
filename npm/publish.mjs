#!/usr/bin/env node
// Adapted from sessionwiki's optional-platform-package publisher.
// Run manually: node npm/publish.mjs [version] [--dry-run]
// --dry-run builds and packs into npm/build; it publishes nothing.
// Cargo.toml is the default version source. Release assets must already exist.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import {
  mkdirSync, writeFileSync, chmodSync, rmSync, readFileSync, copyFileSync, existsSync,
} from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const mainPkgPath = join(here, "package.json");
const mainPkg = JSON.parse(readFileSync(mainPkgPath, "utf8"));
const args = process.argv.slice(2);
const positional = args.filter((a) => !a.startsWith("--"));
if (positional.length > 1 || args.some((a) => a.startsWith("--") && a !== "--dry-run")) {
  throw new Error("usage: node npm/publish.mjs [version] [--dry-run]");
}
const dryRun = args.includes("--dry-run");
const toml = readFileSync(join(here, "..", "Cargo.toml"), "utf8");
const version = positional[0] || toml.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
if (!version || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(version)) {
  throw new Error("expected a release version such as 0.1.0");
}
const SCOPE = "@youdie006";
const PLATFORMS = [
  { pkg: "muxrift-darwin-arm64", os: "darwin", cpu: "arm64", target: "aarch64-apple-darwin" },
  { pkg: "muxrift-darwin-x64", os: "darwin", cpu: "x64", target: "x86_64-apple-darwin" },
  { pkg: "muxrift-linux-x64", os: "linux", cpu: "x64", target: "x86_64-unknown-linux-gnu" },
];
const sh = (cmd, cmdArgs, opts = {}) => execFileSync(cmd, cmdArgs, { stdio: "inherit", ...opts });
const buildDir = join(here, "build");
rmSync(buildDir, { recursive: true, force: true });
mkdirSync(buildDir, { recursive: true });

// Build every platform before publishing any package. Verify release checksums
// before extracting, then copy the binary without changing its contents.
for (const p of PLATFORMS) {
  const dir = join(buildDir, p.pkg);
  mkdirSync(join(dir, "bin"), { recursive: true });
  const stem = `muxrift-v${version}-${p.target}`;
  const url = `https://github.com/youdie006/muxrift/releases/download/v${version}/${stem}.tar.gz`;
  const archive = join(buildDir, `${stem}.tar.gz`);
  const checksum = `${archive}.sha256`;
  sh("curl", ["-fSL", "-o", archive, url]);
  sh("curl", ["-fSL", "-o", checksum, `${url}.sha256`]);
  const want = readFileSync(checksum, "utf8").trim().split(/\s+/)[0];
  const got = createHash("sha256").update(readFileSync(archive)).digest("hex");
  if (!/^[0-9a-f]{64}$/i.test(want) || want.toLowerCase() !== got) {
    throw new Error(`checksum mismatch for ${p.target}`);
  }
  sh("tar", ["-xzf", archive, "-C", buildDir]);
  const extracted = join(buildDir, stem, "muxrift");
  if (!existsSync(extracted)) throw new Error(`archive for ${p.target} did not contain muxrift`);
  const bin = join(dir, "bin", "muxrift");
  copyFileSync(extracted, bin);
  chmodSync(bin, 0o755);
  rmSync(archive);
  rmSync(checksum);
  rmSync(join(buildDir, stem), { recursive: true, force: true });
  copyFileSync(join(here, "..", "LICENSE"), join(dir, "LICENSE"));
  const manifest = {
    name: `${SCOPE}/${p.pkg}`,
    version,
    description: `Prebuilt muxrift binary for ${p.os}-${p.cpu}. Installed automatically by ${SCOPE}/muxrift.`,
    license: mainPkg.license,
    repository: mainPkg.repository,
    homepage: mainPkg.homepage,
    os: [p.os],
    cpu: [p.cpu],
    files: ["bin/muxrift", "LICENSE"],
  };
  writeFileSync(join(dir, "package.json"), JSON.stringify(manifest, null, 2) + "\n");
}
mainPkg.version = version;
mainPkg.optionalDependencies = Object.fromEntries(PLATFORMS.map((p) => [`${SCOPE}/${p.pkg}`, version]));
// Pack a staged wrapper during dry runs, leaving the checked-in manifest alone.
const wrapperDir = dryRun ? join(buildDir, "muxrift") : here;
mkdirSync(wrapperDir, { recursive: true });
for (const file of mainPkg.files) {
  const source = ["README.md", "LICENSE"].includes(file) ? join(here, "..", file) : join(here, file);
  const destination = join(wrapperDir, file);
  if (source === destination) continue;
  mkdirSync(dirname(destination), { recursive: true });
  copyFileSync(source, destination);
}
writeFileSync(join(wrapperDir, "package.json"), JSON.stringify(mainPkg, null, 2) + "\n");

// Publish platform packages first so the main optional dependencies resolve.
const npmArgs = dryRun ? ["pack", "--pack-destination", buildDir] : ["publish", "--access", "public"];
for (const p of PLATFORMS) sh("npm", npmArgs, { cwd: join(buildDir, p.pkg) });
sh("npm", npmArgs, { cwd: wrapperDir });

const { publishSummary, wantedSpecs } = createRequire(import.meta.url)("./summary.js");
const unresolved = [];
if (!dryRun) {
  for (const spec of wantedSpecs(SCOPE, PLATFORMS, version)) {
    const deadline = Date.now() + 120_000;
    for (;;) {
      let seen = "";
      try {
        seen = execFileSync("npm", ["view", spec, "version"], {
          encoding: "utf8", stdio: ["ignore", "pipe", "ignore"],
        }).trim();
      } catch {}
      if (seen === version) break;
      if (Date.now() > deadline) {
        unresolved.push(spec);
        break;
      }
      execFileSync("sleep", ["3"], { stdio: "ignore" });
    }
  }
}
if (dryRun) {
  console.log(`\nDRY RUN complete: tarballs in ${buildDir}, nothing published.`);
} else {
  const { text, ok } = publishSummary(version, PLATFORMS.length, unresolved);
  console.log(text);
  if (!ok) process.exit(1);
}
