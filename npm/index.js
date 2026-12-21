// `node --test npm/` resolves this directory entry point on Node 22.
const { readdirSync } = require("node:fs");
const { join } = require("node:path");
const { pathToFileURL } = require("node:url");
async function loadTests(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const file = join(dir, entry.name);
    if (entry.isDirectory() && entry.name === "bin") await loadTests(file);
    else if (entry.isFile() && entry.name.endsWith(".test.mjs")) await import(pathToFileURL(file));
  }
}
loadTests(__dirname).catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
