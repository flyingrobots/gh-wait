#!/usr/bin/env node
// @flyingrobots/gh-wait-view-compat-shim
import {
  BinaryNotFoundError,
  MISSING_BINARY_EXIT_CODE,
  runGhWaitView,
} from "./launcher.ts";

/** CLI entrypoint delegating directly to the native Rust `gh-wait-view` binary. */
export async function main(
  args: readonly string[] = process.argv.slice(2),
): Promise<number> {
  try {
    return await runGhWaitView(args);
  } catch (err: unknown) {
    if (err instanceof BinaryNotFoundError) {
      process.stderr.write(`${err.message}\n`);
      return MISSING_BINARY_EXIT_CODE;
    }
    const message = err instanceof Error ? err.message : String(err);
    process.stderr.write(
      `gh-wait-view: failed to launch native binary: ${message}\n`,
    );
    return MISSING_BINARY_EXIT_CODE;
  }
}

process.exitCode = await main();
