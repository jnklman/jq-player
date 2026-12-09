#!/usr/bin/env node
// Keeps the patched crates in vendor/ as "upstream release + a recorded diff".
//
//   node scripts/vendor-patches.mjs                            write vendor/patches/<crate>.diff for each crate
//   node scripts/vendor-patches.mjs --check                    fail unless each crate is its release + its diff
//   node scripts/vendor-patches.mjs upgrade <crate> <version>  replace a crate by another release, apply its diff
//
// A crate's release is the version in its Cargo.toml, taken from cargo's cache (~/.cargo/registry/src) or else
// downloaded from crates.io. Only what the copy keeps is compared (its top-level entries: the published examples,
// tests, … are left out of vendor/), with line endings made LF, so a checkout with CRLF compares equal. After an
// upgrade, hunks that do not apply are left as .rej files: carry them over by hand, then run this script without
// arguments to record the new diff (see vendor/README.md).
import { execFileSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const vendor = join(root, "vendor");
const patches = join(vendor, "patches");

const lf = (text) => text.replace(/\r\n/g, "\n");

// Ends the run with `message` (thrown, so the scratch folder is still removed).
class Failure extends Error {}
function fail(message) {
  throw new Failure(message);
}

// The patched crates: the folders of vendor/ with a Cargo.toml.
function crates() {
  return readdirSync(vendor, { withFileTypes: true })
    .filter(
      (entry) =>
        entry.isDirectory() &&
        existsSync(join(vendor, entry.name, "Cargo.toml")),
    )
    .map((entry) => entry.name);
}

// The release a vendored crate is a copy of.
function pinnedVersion(crate) {
  const manifest = readFileSync(join(vendor, crate, "Cargo.toml"), "utf8");
  const version = /\[package\][^[]*?\nversion\s*=\s*"([^"]+)"/.exec(
    manifest,
  )?.[1];
  if (!version) fail(`${crate}: no [package] version in its Cargo.toml`);
  return version;
}

// The folder of a published release: cargo's cache, else downloaded into `scratch`.
async function release(crate, version, scratch) {
  const registry = join(
    process.env.CARGO_HOME ?? join(homedir(), ".cargo"),
    "registry",
    "src",
  );
  if (existsSync(registry)) {
    for (const index of readdirSync(registry)) {
      const dir = join(registry, index, `${crate}-${version}`);
      if (existsSync(join(dir, "Cargo.toml"))) return dir;
    }
  }
  const url = `https://static.crates.io/crates/${crate}/${crate}-${version}.crate`;
  const response = await fetch(url, {
    headers: { "User-Agent": "vendor-patches script" },
  });
  if (!response.ok)
    fail(
      `${crate} ${version}: not in cargo's cache, and ${url} answered ${response.status}`,
    );
  const archive = `${crate}-${version}.crate`;
  writeFileSync(
    join(scratch, archive),
    Buffer.from(await response.arrayBuffer()),
  );
  // A relative name: GNU tar reads "C:..." as a remote host.
  execFileSync("tar", ["-xzf", archive], { cwd: scratch });
  return join(scratch, `${crate}-${version}`);
}

// Every file below `dir`, as paths relative to it with forward slashes.
function files(dir, base = dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    return entry.isDirectory()
      ? files(path, base)
      : [relative(base, path).replace(/\\/g, "/")];
  });
}

// Copies the `entries` (top-level names) of `from` into `to`, text files with LF endings.
function copyNormalized(from, to, entries) {
  for (const entry of entries) {
    const source = join(from, entry);
    if (!existsSync(source)) continue;
    const list = statSync(source).isDirectory()
      ? files(source).map((file) => `${entry}/${file}`)
      : [entry];
    for (const file of list) {
      const bytes = readFileSync(join(from, file));
      const target = join(to, file);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(
        target,
        bytes.includes(0) ? bytes : lf(bytes.toString("utf8")),
      );
    }
  }
}

// The diff from the crate's release to its copy in vendor/, paths relative to the crate (`git apply` with -p1).
async function currentDiff(crate, scratch) {
  const upstream = await release(crate, pinnedVersion(crate), scratch);
  const work = mkdtempSync(join(scratch, `${crate}-`));
  const kept = readdirSync(join(vendor, crate));
  copyNormalized(upstream, join(work, "a"), kept);
  copyNormalized(join(vendor, crate), join(work, "b"), kept);
  const args = [
    "-c",
    "core.autocrlf=false",
    "-c",
    "core.quotepath=false",
    "diff",
    "--no-index",
    "--no-prefix",
    "--no-color",
    "--no-ext-diff",
    "--no-renames",
    "--diff-algorithm=myers",
    "a",
    "b",
  ];
  try {
    execFileSync("git", args, {
      cwd: work,
      encoding: "utf8",
      maxBuffer: 64 << 20,
    });
    return ""; // exit 0: no differences
  } catch (error) {
    if (error.status === 1) return error.stdout; // exit 1: differences
    throw error;
  }
}

const diffFile = (crate) => join(patches, `${crate}.diff`);

async function record(scratch) {
  mkdirSync(patches, { recursive: true });
  for (const crate of crates()) {
    const diff = await currentDiff(crate, scratch);
    writeFileSync(diffFile(crate), diff);
    const count = diff.match(/^diff --git /gm)?.length ?? 0;
    console.log(`${crate} ${pinnedVersion(crate)}: ${count} files patched`);
  }
}

async function check(scratch) {
  let ok = true;
  for (const crate of crates()) {
    const stored = existsSync(diffFile(crate))
      ? lf(readFileSync(diffFile(crate), "utf8"))
      : null;
    if (stored === null) {
      console.error(`${crate}: vendor/patches/${crate}.diff is missing`);
      ok = false;
    } else if ((await currentDiff(crate, scratch)) !== stored) {
      console.error(
        `${crate}: differs from its release + vendor/patches/${crate}.diff`,
      );
      ok = false;
    }
  }
  if (!ok)
    fail(
      "Record the change with `node scripts/vendor-patches.mjs` (and describe it in vendor/README.md).",
    );
  console.log("Every vendored crate is its release plus its recorded diff.");
}

async function upgrade(crate, version, scratch) {
  if (!crates().includes(crate)) fail(`${crate} is not in vendor/`);
  if (!existsSync(diffFile(crate)))
    fail(`vendor/patches/${crate}.diff is missing: record it before upgrading`);
  const from = pinnedVersion(crate);
  const upstream = await release(crate, version, scratch);
  const dir = join(vendor, crate);
  const kept = readdirSync(dir);
  for (const entry of kept)
    rmSync(join(dir, entry), { recursive: true, force: true });
  for (const entry of kept) {
    if (existsSync(join(upstream, entry)))
      cpSync(join(upstream, entry), join(dir, entry), { recursive: true });
    else console.warn(`${entry}: not in ${crate} ${version}, left out`);
  }
  const patch = join(scratch, `${crate}.diff`);
  writeFileSync(patch, lf(readFileSync(diffFile(crate), "utf8")));
  const directory = relative(root, dir).replace(/\\/g, "/");
  try {
    execFileSync(
      "git",
      ["apply", "-p1", "--reject", `--directory=${directory}`, patch],
      {
        cwd: root,
        stdio: "inherit",
      },
    );
    console.log(`${crate} ${from} → ${version}: the diff applied.`);
  } catch {
    console.log(
      `${crate} ${from} → ${version}: some hunks did not apply; carry over the .rej files in ${directory}.`,
    );
  }
  console.log(
    "Then: delete the .rej files, run `node scripts/vendor-patches.mjs` to record the diff, update vendor/README.md " +
      "and build (the other gpui-pre-* crates and gpui-kit must agree with the new version in Cargo.lock).",
  );
}

const scratch = mkdtempSync(join(tmpdir(), "vendor-patches-"));
try {
  const [command, ...rest] = process.argv.slice(2);
  if (command === undefined) await record(scratch);
  else if (command === "--check") await check(scratch);
  else if (command === "upgrade" && rest.length === 2)
    await upgrade(rest[0], rest[1], scratch);
  else
    fail(
      "usage: node scripts/vendor-patches.mjs [--check | upgrade <crate> <version>]",
    );
} catch (error) {
  if (!(error instanceof Failure)) throw error;
  console.error(error.message);
  process.exitCode = 1;
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
