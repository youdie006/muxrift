// Every packaging test and its children use disposable configuration homes.
import { beforeEach, afterEach } from "node:test";
import { mkdtempSync, mkdirSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const names = ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"];
let root;
let original;
beforeEach(() => {
  // macOS tmpdir() is behind /var -> /private/var; child processes report the real path.
  root = realpathSync(mkdtempSync(join(tmpdir(), "muxrift-npm-test-")));
  original = Object.fromEntries(names.map((name) => [name, process.env[name]]));
  for (const name of names) {
    process.env[name] = join(root, name);
    mkdirSync(process.env[name]);
  }
});
afterEach(() => {
  for (const name of names) {
    if (original[name] === undefined) delete process.env[name];
    else process.env[name] = original[name];
  }
  rmSync(root, { recursive: true, force: true });
});
