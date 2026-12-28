import {
  spawn,
  type ChildProcess,
  type SpawnOptions,
  type StdioOptions,
} from "node:child_process";
import {
  accessSync,
  closeSync,
  constants as fsConstants,
  existsSync,
  openSync,
  readSync,
  realpathSync,
  statSync,
} from "node:fs";
import { createRequire } from "node:module";
import { constants as osConstants } from "node:os";
import { delimiter, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** Environment variable that overrides the native `gh-wait-view` binary path. */
export const GH_WAIT_VIEW_BIN_ENV: "GH_WAIT_VIEW_BIN" = "GH_WAIT_VIEW_BIN";

/** Exit status emitted when the native `gh-wait-view` binary cannot be located. */
export const MISSING_BINARY_EXIT_CODE: 1 = 1;

/** Optional platform package names searched for prebuilt native binaries. */
export const PLATFORM_PACKAGES: Readonly<Record<string, string>> = {
  "darwin-arm64": "@flyingrobots/gh-wait-view-darwin-arm64",
  "darwin-x64": "@flyingrobots/gh-wait-view-darwin-x64",
  "linux-arm64": "@flyingrobots/gh-wait-view-linux-arm64",
  "linux-x64": "@flyingrobots/gh-wait-view-linux-x64",
};

/** Options controlling how the native `gh-wait-view` executable is located. */
export interface BinaryResolutionOptions {
  readonly env?: Readonly<Record<string, string | undefined>> | undefined;
  readonly platform?: string | undefined;
  readonly arch?: string | undefined;
  readonly currentScriptPath?: string | undefined;
}

/** Resolved native binary path and the source that provided it. */
export interface ResolvedBinary {
  readonly path: string;
  readonly source: "env" | "platform-package" | "path";
}

/** Options for spawning the native `gh-wait-view` process. */
export interface SpawnGhWaitViewOptions extends BinaryResolutionOptions {
  readonly cwd?: string | undefined;
  readonly stdio?: StdioOptions | undefined;
}

/** Options for running `gh-wait-view` to completion with POSIX signal forwarding. */
export interface RunGhWaitViewOptions extends SpawnGhWaitViewOptions {}

/** Error raised when no native `gh-wait-view` executable can be found. */
export class BinaryNotFoundError extends Error {
  readonly binaryName: string;
  readonly platformKey: string;
  readonly envVar: string;

  constructor(message: string, platformKey: string) {
    super(message);
    this.name = "BinaryNotFoundError";
    this.binaryName = "gh-wait-view";
    this.platformKey = platformKey;
    this.envVar = GH_WAIT_VIEW_BIN_ENV;
  }
}

const FORWARDED_SIGNALS: readonly ("SIGINT" | "SIGTERM" | "SIGCONT")[] = [
  "SIGINT",
  "SIGTERM",
  "SIGCONT",
];

function isExecutableFile(filePath: string): boolean {
  if (!existsSync(filePath)) {
    return false;
  }
  try {
    if (!statSync(filePath).isFile()) {
      return false;
    }
    if (process.platform !== "win32") {
      accessSync(filePath, fsConstants.X_OK);
    }
    return true;
  } catch {
    return false;
  }
}

function safeRealpath(filePath: string | undefined): string | undefined {
  if (!filePath) {
    return undefined;
  }
  try {
    return realpathSync(filePath);
  } catch {
    return undefined;
  }
}

function resolveFromPlatformPackage(
  platformKey: string,
  binaryFile: string,
): string | undefined {
  const pkgName = PLATFORM_PACKAGES[platformKey];
  if (!pkgName) {
    return undefined;
  }
  try {
    const req = createRequire(import.meta.url);
    const candidate = req.resolve(`${pkgName}/bin/${binaryFile}`);
    return isExecutableFile(candidate) ? candidate : undefined;
  } catch {
    return undefined;
  }
}

const SHIM_SHEBANG_RE =
  /^#!\s*(?:\/usr\/bin\/env\s+(?:-S\s+)?(?:node|bun|deno)\b|\/\S+\/(?:node|bun|deno)\b)/;
const JS_TS_EXT_RE = /\.(?:[cm]?js|[cm]?ts)$/i;

function isCompatibilityShim(candidatePath: string): boolean {
  if (JS_TS_EXT_RE.test(candidatePath)) {
    return true;
  }
  let fd: number | undefined;
  try {
    fd = openSync(candidatePath, "r");
    const buf = new Uint8Array(512);
    const bytesRead = readSync(fd, buf, 0, buf.length, 0);
    const head = new TextDecoder().decode(buf.subarray(0, bytesRead));
    if (SHIM_SHEBANG_RE.test(head)) {
      return true;
    }
    return (
      head.includes("@flyingrobots/gh-wait-compat-shim") ||
      head.includes("@flyingrobots/gh-wait-view-compat-shim")
    );
  } catch {
    return false;
  } finally {
    if (fd !== undefined) {
      try {
        closeSync(fd);
      } catch {
        // Ignore close error on read-only probe.
      }
    }
  }
}

function resolveFromPath(
  pathValue: string | undefined,
  binaryFile: string,
  excludedRealPaths: ReadonlySet<string>,
): string | undefined {
  if (pathValue === undefined) {
    return undefined;
  }
  for (const dir of pathValue.split(delimiter)) {
    const candidate = resolve(dir || ".", binaryFile);
    if (!isExecutableFile(candidate)) {
      continue;
    }
    const real = safeRealpath(candidate);
    if (real && excludedRealPaths.has(real)) {
      continue;
    }
    if (isCompatibilityShim(real ?? candidate)) {
      continue;
    }
    return candidate;
  }
  return undefined;
}

/**
 * Resolves the native Rust `gh-wait-view` executable from `GH_WAIT_VIEW_BIN`,
 * an installed platform optional package, or `PATH` (skipping this JS shim).
 */
export function resolveGhWaitViewBinary(
  options: BinaryResolutionOptions = {},
): ResolvedBinary {
  const env = options.env ?? process.env;
  const platform = options.platform ?? process.platform;
  const arch = options.arch ?? process.arch;
  const platformKey = `${platform}-${arch}`;
  const binaryFile = platform === "win32" ? "gh-wait-view.exe" : "gh-wait-view";

  const excluded = new Set<string>();
  const moduleReal = safeRealpath(fileURLToPath(import.meta.url));
  if (moduleReal) {
    excluded.add(moduleReal);
  }
  const scriptReal = safeRealpath(options.currentScriptPath ?? process.argv[1]);
  if (scriptReal) {
    excluded.add(scriptReal);
  }

  const rawOverride = env[GH_WAIT_VIEW_BIN_ENV]?.trim();
  if (rawOverride) {
    const overridePath = resolve(rawOverride);
    const overrideReal = safeRealpath(overridePath);
    if (
      !isExecutableFile(overridePath) ||
      (overrideReal && excluded.has(overrideReal)) ||
      isCompatibilityShim(overrideReal ?? overridePath)
    ) {
      throw new BinaryNotFoundError(
        `${GH_WAIT_VIEW_BIN_ENV}=${rawOverride} does not point to a native gh-wait-view binary.\n` +
          "Install the native Rust binary with:\n" +
          "  cargo install gh-wait-view\n" +
          `Or set ${GH_WAIT_VIEW_BIN_ENV} to a valid native gh-wait-view executable.`,
        platformKey,
      );
    }
    return { path: overridePath, source: "env" };
  }

  const fromPackage = resolveFromPlatformPackage(platformKey, binaryFile);
  if (fromPackage) {
    return { path: fromPackage, source: "platform-package" };
  }

  const fromPath = resolveFromPath(env["PATH"], binaryFile, excluded);
  if (fromPath) {
    return { path: fromPath, source: "path" };
  }

  throw new BinaryNotFoundError(
    `Could not locate the native \`gh-wait-view\` binary for ${platformKey}.\n` +
      "Install the native Rust binary with:\n" +
      "  cargo install gh-wait-view\n" +
      `Or set ${GH_WAIT_VIEW_BIN_ENV} to an existing \`gh-wait-view\` executable.`,
    platformKey,
  );
}

/** Spawns the resolved native Rust `gh-wait-view` binary with the given arguments. */
export function spawnGhWaitView(
  args: readonly string[],
  options: SpawnGhWaitViewOptions = {},
): ChildProcess {
  const resolved = resolveGhWaitViewBinary(options);
  const spawnOptions: SpawnOptions = {
    stdio: options.stdio ?? "inherit",
    env: options.env ?? process.env,
    ...(options.cwd !== undefined ? { cwd: options.cwd } : {}),
  };
  return spawn(resolved.path, [...args], spawnOptions);
}

function exitCodeForSignal(signal: string): number {
  const signalTable = osConstants.signals as Readonly<
    Record<string, number | undefined>
  >;
  const num = signalTable[signal];
  return typeof num === "number" ? 128 + num : 1;
}

/**
 * Runs the native Rust `gh-wait-view` binary to completion, forwarding
 * `SIGINT`, `SIGTERM`, and `SIGCONT` from the Node wrapper to the child process.
 */
export function runGhWaitView(
  args: readonly string[] = process.argv.slice(2),
  options: RunGhWaitViewOptions = {},
): Promise<number> {
  const child = spawnGhWaitView(args, options);
  return new Promise<number>((resolveCode, rejectError) => {
    const handlers = new Map<"SIGINT" | "SIGTERM" | "SIGCONT", () => void>();

    const cleanup = (): void => {
      for (const [sig, handler] of handlers) {
        process.off(sig, handler);
      }
      handlers.clear();
    };

    for (const sig of FORWARDED_SIGNALS) {
      const handler = (): void => {
        if (child.exitCode === null && child.signalCode === null) {
          try {
            child.kill(sig);
          } catch {
            // Ignore race if child exited right before signal delivery.
          }
        }
      };
      handlers.set(sig, handler);
      process.on(sig, handler);
    }

    child.once("error", (err: Error) => {
      cleanup();
      rejectError(err);
    });

    child.once("close", (code: number | null, signal: string | null) => {
      cleanup();
      if (typeof code === "number") {
        resolveCode(code);
        return;
      }
      if (signal) {
        resolveCode(exitCodeForSignal(signal));
        return;
      }
      resolveCode(1);
    });
  });
}
