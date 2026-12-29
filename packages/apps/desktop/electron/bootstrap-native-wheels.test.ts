import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { afterAll, beforeAll, describe, expect, it } from "vitest";

// The packaged bootstrap installs the prebuilt Rust extensions that ship beside
// its resources. The shell checks out the exact commit they were built from, so
// a wheel built from other sources, or no wheels at all, is a broken install;
// only a developer build may start without them.
const sourceResources = path.resolve(import.meta.dirname, "..", "resources", "bootstrap");
const rootPackage = path.resolve(import.meta.dirname, "..", "..", "..", "..", "package.json");
const pinnedPackageManager = (JSON.parse(readFileSync(rootPackage, "utf8")) as { packageManager: string })
  .packageManager;
const pinnedPnpmVersion = /^pnpm@(\d+\.\d+\.\d+)\+/.exec(pinnedPackageManager)?.[1] ?? "";

// The helper needs a real interpreter; the rest of the toolchain is faked.
const realPython = (() => {
  if (process.platform === "win32") return "";
  const found = spawnSync("/bin/sh", ["-c", "command -v python3"], { encoding: "utf8" });
  return found.status === 0 ? found.stdout.trim() : "";
})();

const NATIVE_INPUT_FILES = [
  ".cargo/config.toml",
  "Cargo.lock",
  "Cargo.toml",
  "crates/automation/Cargo.toml",
  "crates/automation/src/lib.rs",
  "crates/core/Cargo.toml",
  "crates/core/data/orders/order_rules.json",
  "crates/core/src/lib.rs",
  "crates/models/Cargo.toml",
  "crates/models/src/lib.rs",
  "crates/py/Cargo.toml",
  "crates/py/src/lib.rs",
  "crates/store/Cargo.toml",
  "crates/store/schemas/catalogue.json",
  "crates/store/src/lib.rs",
  "crates/strategy/Cargo.toml",
  "crates/strategy/src/lib.rs",
  "crates/view/Cargo.toml",
  "crates/view/src/lib.rs",
  "packages/core/native/pyproject.toml",
  "packages/core/native/python/flinttrade_native/__init__.py",
  "rust-toolchain.toml",
  "crates/backtest/Cargo.toml",
  "crates/backtest/playbooks/opening_range.txt",
  "crates/backtest/src/lib.rs",
  "crates/backtest-py/Cargo.toml",
  "crates/backtest-py/src/lib.rs",
  "crates/strategy/Cargo.toml",
  "crates/strategy/src/lib.rs",
  "packages/core/ticks/pyproject.toml",
  "packages/core/ticks/python/tick_engine/__init__.py",
];
const WHEELS = [
  "flinttrade_ticks-0.0.1-cp314-abi3-linux_x86_64.whl",
  "flinttrade_native-0.0.1-cp314-abi3-linux_x86_64.whl",
];

describe.runIf(realPython !== "")("bootstrap installs the prebuilt Rust extensions", () => {
  const inheritedUmask = process.umask(0o077);
  let root = "";
  let resources = "";
  let candidate = "";
  let tools = "";
  let uv = "";
  let node = "";
  let pnpm = "";
  let script = "";
  let uvLog = "";
  let pythonLog = "";

  beforeAll(() => {
    root = realpathSync(mkdtempSync(path.join(tmpdir(), "flinttrade-native-wheels-")));
    resources = path.join(root, "app", "resources");
    const bootstrap = path.join(resources, "bootstrap");
    mkdirSync(bootstrap, { recursive: true });
    for (const name of ["flinttrade-bootstrap.sh", "flinttrade-native-wheels.py"]) {
      copyFileSync(path.join(sourceResources, name), path.join(bootstrap, name));
    }
    script = path.join(bootstrap, "flinttrade-bootstrap.sh");
    candidate = path.join(root, "workspace", "source", "FlintTrade");
    tools = path.join(root, "workspace", "tools");
    uvLog = path.join(root, "uv.log");
    pythonLog = path.join(root, "python.log");
    for (const required of ["package.json", "pyproject.toml", "uv.lock", "pnpm-lock.yaml", "packages/apps/terminal/package.json"]) {
      const target = path.join(candidate, required);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, required === "package.json" ? `${JSON.stringify({ packageManager: pinnedPackageManager })}\n` : "{}\n");
    }
    for (const input of NATIVE_INPUT_FILES) {
      const target = path.join(candidate, input);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, `${input}\n`);
    }

    const stagedPythonHome = path.join(tools, "python", "cpython-3.14.8", "bin");
    mkdirSync(stagedPythonHome, { recursive: true, mode: 0o700 });
    // Renames go through the managed Python in the real bootstrap; the helper
    // runs on a real interpreter; `check` would import the installed modules.
    writeFileSync(
      path.join(stagedPythonHome, "python3.14"),
      `#!/bin/sh
if [ "\${1-}" = -I ] && [ "\${2-}" = -S ] && [ "\${3-}" = -c ]; then
  mv "\${5}" "\${6}"
  exit $?
fi
printf '%s\\n' "$*" >> '${pythonLog}'
case "\${3-}" in
  check) exit 0 ;;
esac
exec '${realPython}' "$@"
`,
    );
    chmodSync(path.join(stagedPythonHome, "python3.14"), 0o755);

    node = path.join(tools, "node", "bin", "node");
    pnpm = path.join(tools, "pnpm", "pnpm");
    uv = path.join(tools, "uv", "uv");
    for (const executable of [node, pnpm, uv]) mkdirSync(path.dirname(executable), { recursive: true });
    writeFileSync(node, "#!/bin/sh\nprintf '%s\\n' v26.11.1\n");
    writeFileSync(pnpm, `#!/bin/sh\nif [ "\${1-}" = --version ]; then printf '%s\\n' ${pinnedPnpmVersion}; fi\nexit 0\n`);
    writeFileSync(
      uv,
      `#!/bin/sh
printf '%s\\n' "$*" >> '${uvLog}'
if [ "\${1-}" = venv ]; then
  target=\${5-}
  mkdir -p "\$target/lib" "\$target/bin"
  ln -s lib "\$target/lib64"
  ln -s '${stagedPythonHome}/python3.14' "\$target/bin/python"
  ln -s python "\$target/bin/python3"
  ln -s python "\$target/bin/python3.14"
  printf '%s\\n' 'home = ${stagedPythonHome}' 'uv = 0.13.1' 'version_info = 3.14.8' 'relocatable = true' > "\$target/pyvenv.cfg"
fi
exit 0
`,
    );
    for (const executable of [node, pnpm, uv]) chmodSync(executable, 0o755);
  });

  afterAll(() => {
    process.umask(inheritedUmask);
    if (root) rmSync(root, { force: true, recursive: true });
  });

  const writeBundle = (): string => {
    const wheels = path.join(resources, "native-wheels");
    rmSync(wheels, { force: true, recursive: true });
    mkdirSync(wheels, { recursive: true });
    for (const wheel of WHEELS) writeFileSync(path.join(wheels, wheel), `${wheel} bytes\n`);
    const manifest = spawnSync(
      realPython,
      [
        "-I",
        path.join(sourceResources, "flinttrade-native-wheels.py"),
        "manifest",
        "--source-root",
        candidate,
        "--wheel-dir",
        wheels,
        "--platform",
        "linux-x64",
      ],
      { encoding: "utf8" },
    );
    expect(manifest.status, manifest.stderr).toBe(0);
    return wheels;
  };

  const runBootstrap = (development?: "0" | "1") => {
    rmSync(uvLog, { force: true });
    rmSync(pythonLog, { force: true });
    rmSync(path.join(candidate, ".venv"), { force: true, recursive: true });
    return spawnSync("/bin/sh", [script, candidate, uv, node, pnpm, tools, pinnedPnpmVersion], {
      encoding: "utf8",
      env: {
        PATH: "/usr/bin:/bin",
        ...(development === undefined ? {} : { FLINTTRADE_DESKTOP_DEVELOPMENT: development }),
      },
    });
  };

  const pipInstalls = (): string[] =>
    existsSync(uvLog)
      ? readFileSync(uvLog, "utf8")
          .split("\n")
          .filter((line) => line.startsWith("pip install"))
      : [];

  it("installs both wheels offline, after the frozen sync, and checks they import", () => {
    const wheels = writeBundle();
    const result = runBootstrap();
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toContain("Installing the prebuilt Rust extensions");
    const log = readFileSync(uvLog, "utf8").split("\n");
    const sync = log.findIndex((line) => line.startsWith("sync --frozen"));
    const installs = pipInstalls();
    expect(installs).toHaveLength(2);
    expect(log.indexOf(installs[0]!)).toBeGreaterThan(sync);
    for (const wheel of WHEELS) {
      expect(installs.some((line) => line.endsWith(path.join(wheels, wheel)))).toBe(true);
    }
    for (const line of installs) {
      expect(line).toContain("--no-deps --no-index --offline --no-config");
      expect(line).toContain(`--python ${candidate}/.venv.flinttrade-swap.`);
    }
    expect(readFileSync(pythonLog, "utf8")).toMatch(/flinttrade-native-wheels\.py check --manifest /);
    expect(readdirSync(candidate).filter((entry) => entry.startsWith(".venv.flinttrade-"))).toEqual([]);
  });

  it.each(["0", "1"] as const)(
    "refuses a checkout whose Rust sources differ from the ones the wheels were built from (developer build %s)",
    (development) => {
      writeBundle();
      const changed = path.join(candidate, "crates", "core", "src", "lib.rs");
      const original = readFileSync(changed);
      writeFileSync(changed, "// a newer core\n");
      try {
        const result = runBootstrap(development);
        expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(68);
        // Both wheels build from the shared core crate, so both are refused.
        expect(result.stderr).toContain("native wheel source mismatch (flinttrade-ticks, flinttrade-native)");
        expect(result.stderr).toContain(
          "FlintTrade install is broken: the app's Rust extensions do not match the FlintTrade release it runs.",
        );
        expect(pipInstalls()).toEqual([]);
        expect(existsSync(path.join(candidate, ".venv"))).toBe(false);
        expect(readdirSync(candidate).filter((entry) => entry.startsWith(".venv.flinttrade-"))).toEqual([]);
      } finally {
        writeFileSync(changed, original);
      }
    },
  );

  it("refuses a bundled wheel that differs from the release record", () => {
    const wheels = writeBundle();
    writeFileSync(path.join(wheels, WHEELS[0]!), "tampered\n");
    const result = runBootstrap();
    expect(result.status).toBe(68);
    expect(result.stderr).toContain("does not match its recorded SHA-256");
    expect(pipInstalls()).toEqual([]);
    expect(existsSync(path.join(candidate, ".venv"))).toBe(false);
    expect(readdirSync(candidate).filter((entry) => entry.startsWith(".venv.flinttrade-"))).toEqual([]);
  });

  it.each([undefined, "0"] as const)(
    "refuses to build when a release shell carries no extensions (developer flag %s)",
    (development) => {
      rmSync(path.join(resources, "native-wheels"), { force: true, recursive: true });
      const result = runBootstrap(development);
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(68);
      expect(result.stderr).toContain(
        "FlintTrade install is broken: the app carries no prebuilt Rust extensions. Reinstall the FlintTrade app.",
      );
      expect(pipInstalls()).toEqual([]);
      expect(existsSync(path.join(candidate, ".venv"))).toBe(false);
    },
  );

  it("warns and builds without extensions only in a developer build", () => {
    rmSync(path.join(resources, "native-wheels"), { force: true, recursive: true });
    const result = runBootstrap("1");
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stderr).toContain(
      "WARNING: this developer build of FlintTrade carries no prebuilt Rust extensions; the backend starts without them.",
    );
    expect(pipInstalls()).toEqual([]);
  });
});
