import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync, readFileSync, chmodSync, mkdtempSync, openSync, closeSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const repo = fileURLToPath(new URL("../", import.meta.url));
export const targets = ["aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-unknown-linux-gnu"];
export function executable(file, text) {
  mkdirSync(join(file, ".."), { recursive: true });
  writeFileSync(file, text);
  chmodSync(file, 0o755);
}
export function fixtures() {
  const root = join(process.env.HOME, "fixtures");
  mkdirSync(root);
  const downloads = join(root, "downloads");
  const bin = join(root, "bin");
  mkdirSync(downloads);
  mkdirSync(bin);
  for (const target of targets) {
    const stem = `muxrift-v0.1.0-${target}`;
    mkdirSync(join(root, stem));
    executable(join(root, stem, "muxrift"), '#!/bin/sh\nprintf "muxrift 0.1.0\\n"\n');
    const archive = join(downloads, `${stem}.tar.gz`);
    execFileSync("tar", ["czf", archive, "-C", root, stem], { stdio: "inherit" });
    const hash = createHash("sha256").update(readFileSync(archive)).digest("hex");
    writeFileSync(`${archive}.sha256`, `${hash}  ${stem}.tar.gz\n`);
  }
  executable(join(bin, "curl"), `#!/bin/sh
set -eu
dest=
url=
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) dest=$2; shift 2 ;;
    -w) shift 2 ;;
    -*) shift ;;
    *) url=$1; shift ;;
  esac
done
printf '%s\\n' "$url" >> "$CURL_LOG"
case "$url" in
  https://github.com/youdie006/muxrift/releases/latest)
    printf 'https://github.com/youdie006/muxrift/releases/tag/v0.1.0'; exit 0 ;;
  https://github.com/youdie006/muxrift/releases/download/v0.1.0/*) ;;
  *) echo "unexpected download: $url" >&2; exit 1 ;;
esac
cp "$DOWNLOADS/\${url##*/}" "$dest"
`);
  return {
    root, downloads, bin,
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, DOWNLOADS: downloads, CURL_LOG: join(root, "curl.log") },
  };
}
export function run(cmd, args, options = {}) {
  // Files keep captured output available on restricted runners without pipes.
  const capture = mkdtempSync(join(process.env.HOME, "capture-"));
  const stdout = join(capture, "stdout");
  const stderr = join(capture, "stderr");
  const out = openSync(stdout, "w");
  const err = openSync(stderr, "w");
  let result;
  try {
    result = spawnSync(cmd, args, { timeout: 30_000, ...options, stdio: ["ignore", out, err] });
  } finally {
    closeSync(out);
    closeSync(err);
  }
  return { ...result, stdout: readFileSync(stdout, "utf8"), stderr: readFileSync(stderr, "utf8") };
}
