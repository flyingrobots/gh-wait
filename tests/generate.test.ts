import { describe, expect, test } from "bun:test";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import {
  checkFresh,
  CLI_DIR,
  CLI_SDL,
  DOCKERFILE,
  MANIFEST,
  MESSAGES_TS,
  readConfig,
  SCHEMAS_DIR,
  SDL,
} from "../scripts/generate.ts";

const ROOT = resolve(import.meta.dir, "..");

function copyFixtureTree(): string {
  const dir = mkdtempSync(join(tmpdir(), "gh-wait-gen-test-"));
  for (const rel of [
    "package.json",
    SDL,
    CLI_SDL,
    DOCKERFILE,
    MANIFEST,
    MESSAGES_TS,
    `${SCHEMAS_DIR}/gh-wait.snapshot.schema.json`,
    `${CLI_DIR}/cli.parser.ts`,
    `${CLI_DIR}/cli.provenance.json`,
    `${CLI_DIR}/cli.schemas.ts`,
    `${CLI_DIR}/cli.types.ts`,
  ]) {
    const dest = join(dir, rel);
    mkdirSync(dirname(dest), { recursive: true });
    cpSync(join(ROOT, rel), dest);
  }
  return dir;
}

describe("schema generation toolchain", () => {
  test("committed generated artifacts match SDLs and manifest", () => {
    expect(checkFresh(ROOT)).toEqual([]);
  });

  test("package.json pins exact wesley, wesleyParleyVous, and wesleyCliRev", () => {
    const cfg = readConfig(ROOT);
    expect(cfg.wesley).toMatch(/^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/);
    expect(cfg.wesleyParleyVous).toMatch(/^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/);
    expect(cfg.wesleyCliRev).toMatch(/^[0-9a-f]{40}$/);
  });

  test("spec/generate/Dockerfile preserves hermeticity invariants", () => {
    const dockerfile = readFileSync(join(ROOT, DOCKERFILE), "utf8");
    expect(dockerfile).toMatch(
      /^# syntax=docker\/dockerfile:[^\n]+@sha256:[a-f0-9]{64}/m,
    );
    const fromLines = dockerfile
      .split("\n")
      .map((line) => line.trim())
      .filter((line) => line.startsWith("FROM "));
    expect(fromLines.length).toBeGreaterThanOrEqual(3);
    for (const line of fromLines) {
      if (line.startsWith("FROM scratch")) continue;
      expect(line).toMatch(/^FROM [^\s]+@sha256:[a-f0-9]{64}\b/);
    }
    expect(dockerfile).toContain(
      'cargo install wesley-cli --locked --version "=${WESLEY}"',
    );
    expect(dockerfile).toContain(
      'cargo install wesley-parley-vous --locked --version "=${WESLEY_PARLEY_VOUS}"',
    );
    expect(dockerfile).toContain(
      'cargo install --git https://github.com/flyingrobots/wesley-cli --rev "${WESLEY_CLI_REV}" --locked wesley-cli-bin',
    );
    expect(dockerfile).toContain(
      'RUN --network=none test "$(ls /sys/class/net)" = lo',
    );
  });

  test("checkFresh flags hand-edited SDL, CLI SDL, schema, TypeScript, CLI parser, Dockerfile, config, and extra files", () => {
    const cases: Array<{
      name: string;
      mutate: (dir: string) => void;
      expectedCode: string;
    }> = [
      {
        name: "edited SDL",
        mutate: (dir) => writeFileSync(join(dir, SDL), "# mutated\n"),
        expectedCode: "sdl.stale",
      },
      {
        name: "edited CLI SDL",
        mutate: (dir) => writeFileSync(join(dir, CLI_SDL), "# mutated\n"),
        expectedCode: "cli_sdl.stale",
      },
      {
        name: "edited Dockerfile",
        mutate: (dir) => writeFileSync(join(dir, DOCKERFILE), "# mutated\n"),
        expectedCode: "dockerfile.stale",
      },
      {
        name: "changed generator version",
        mutate: (dir) => {
          const pkgPath = join(dir, "package.json");
          const pkg = JSON.parse(readFileSync(pkgPath, "utf8")) as {
            config: {
              wesley: string;
              wesleyParleyVous: string;
              wesleyCliRev: string;
            };
          };
          pkg.config.wesley = "9.9.9";
          writeFileSync(pkgPath, JSON.stringify(pkg, null, 2));
        },
        expectedCode: "generator.stale",
      },
      {
        name: "hand-edited JSON Schema",
        mutate: (dir) =>
          writeFileSync(
            join(dir, SCHEMAS_DIR, "gh-wait.snapshot.schema.json"),
            "{}\n",
          ),
        expectedCode: "schema.stale",
      },
      {
        name: "hand-edited TypeScript bindings",
        mutate: (dir) =>
          writeFileSync(join(dir, MESSAGES_TS), "export interface Broken {}\n"),
        expectedCode: "typescript.stale",
      },
      {
        name: "hand-edited CLI parser",
        mutate: (dir) =>
          writeFileSync(join(dir, CLI_DIR, "cli.parser.ts"), "// tampered\n"),
        expectedCode: "cli.stale",
      },
      {
        name: "unrecorded schema file",
        mutate: (dir) =>
          writeFileSync(join(dir, SCHEMAS_DIR, "rogue.schema.json"), "{}\n"),
        expectedCode: "schema.unrecorded",
      },
      {
        name: "missing manifest",
        mutate: (dir) => rmSync(join(dir, MANIFEST)),
        expectedCode: "manifest.unreadable",
      },
    ];

    for (const c of cases) {
      const dir = copyFixtureTree();
      try {
        c.mutate(dir);
        const codes = checkFresh(dir).map((p) => p.code);
        expect(codes, c.name).toContain(c.expectedCode);
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
  });
});
