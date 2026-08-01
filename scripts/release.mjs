import { readFileSync, writeFileSync } from "node:fs";
import { execSync } from "node:child_process";

const argv = process.argv.slice(2);
const dryRun = argv.includes("--preview") || argv.includes("-n") || !!process.env.RELEASE_PREVIEW;
const bumpTo = argv.find((a) => /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(a));

const FILES = {
  "package.json": setJsonVersion,
  "src-tauri/tauri.conf.json": setJsonVersion,
  "src-tauri/Cargo.toml": setCargoVersion,
};

function read(p) {
  return readFileSync(p, "utf8");
}

function currentVersion() {
  return JSON.parse(read("package.json")).version;
}

function setJsonVersion(file, version) {
  const data = JSON.parse(read(file));
  data.version = version;
  writeFileSync(file, JSON.stringify(data, null, 2).replace(/\n$/, "") + "\n");
}

function setCargoVersion(file, version) {
  const src = read(file);
  const next = src.replace(
    /(\[package\][\s\S]*?version\s*=\s*)"[^"]*"/,
    `$1"${version}"`,
  );
  if (next === src) throw new Error(`could not find [package] version in ${file}`);
  writeFileSync(file, next);
}

function gitIsClean() {
  return execSync("git status --porcelain --untracked-files=no").toString().trim().length === 0;
}

function gitTags() {
  return new Set(execSync("git tag --list").toString().trim().split(/\s+/).filter(Boolean));
}

function run(label, cmd) {
  if (dryRun) {
    console.log(`  dry-run ▸ ${cmd}`);
    return;
  }
  console.log(`  ${label} ▸ ${cmd}`);
  execSync(cmd, { stdio: "inherit" });
}

function bail(msg) {
  console.error(`\u2717 ${msg}`);
  process.exit(1);
}

if (bumpTo && dryRun === false && !gitIsClean()) {
  bail("working tree is dirty — commit or stash before releasing.");
}

const cur = currentVersion();
const target = bumpTo ?? cur;
const tag = `v${target}`;

console.log(`AccSwitch release — current ${cur}, target ${target}, tag ${tag}${dryRun ? " (dry-run)" : ""}`);

if (gitTags().has(tag)) {
  bail(`tag ${tag} already exists. Pick a newer version, or delete it with: git tag -d ${tag}`);
}

if (target !== cur) {
  console.log("Bumping version files:");
  for (const [file, apply] of Object.entries(FILES)) {
    console.log(`  ${file}: ${cur} -> ${target}`);
    if (!dryRun) apply(file, target);
  }
  run("commit", `git add ${Object.keys(FILES).join(" ")} && git commit -m "release ${tag}"`);
} else {
  console.log("No version change — tagging the current commit.");
}

run("tag", `git tag ${tag}`);
run("push branch", "git push origin HEAD");
run("push tag", `git push origin ${tag}`);

if (!dryRun) {
  console.log(`\u2713 ${tag} pushed. The release workflow will build, sign, and publish.`);
  console.log("  https://github.com/viorizz/AccSwitch/actions");
}
