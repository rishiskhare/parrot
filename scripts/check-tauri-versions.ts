// `tauri build` fails when an @tauri-apps npm package and its Rust crate are on
// different major.minor versions, but only release builds run it. This runs
// the same check on every pull request. Run after `bun install`.
import { readFileSync } from "node:fs";

const pkg = JSON.parse(readFileSync("package.json", "utf8"));
const npmPackages = Object.keys({
  ...pkg.dependencies,
  ...pkg.devDependencies,
}).filter(
  (name) => name.startsWith("@tauri-apps/") && name !== "@tauri-apps/cli",
);

const crateVersions = new Map<string, string>();
const cargoLock = readFileSync("src-tauri/Cargo.lock", "utf8");
for (const [, name, version] of cargoLock.matchAll(
  /^name = "(.+)"\nversion = "(.+)"$/gm,
)) {
  crateVersions.set(name, version);
}

const majorMinor = (version: string) =>
  version.split(".").slice(0, 2).join(".");

let mismatched = false;
for (const npmName of npmPackages) {
  // @tauri-apps/api pairs with the tauri crate, @tauri-apps/plugin-x with tauri-plugin-x.
  const crateName =
    npmName === "@tauri-apps/api"
      ? "tauri"
      : `tauri-${npmName.slice("@tauri-apps/".length)}`;
  const npmVersion = JSON.parse(
    readFileSync(`node_modules/${npmName}/package.json`, "utf8"),
  ).version;
  const crateVersion = crateVersions.get(crateName);

  if (!crateVersion) {
    console.error(
      `${npmName} ${npmVersion} has no ${crateName} crate in Cargo.lock`,
    );
    mismatched = true;
  } else if (majorMinor(npmVersion) !== majorMinor(crateVersion)) {
    console.error(
      `${npmName} ${npmVersion} doesn't match ${crateName} ${crateVersion}`,
    );
    mismatched = true;
  } else {
    console.log(
      `${npmName} ${npmVersion} matches ${crateName} ${crateVersion}`,
    );
  }
}

process.exit(mismatched ? 1 : 0);
