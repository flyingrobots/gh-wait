import { describe, expect, test } from "bun:test";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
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
  RUST_DIR,
  RUST_SCHEMAS_DIR,
  SCHEMAS_DIR,
  SDL,
  writeGenerated,
} from "../scripts/generate.ts";

const ROOT = resolve(import.meta.dir, "..");
const RUST_ARTIFACTS = [
  `${RUST_DIR}/messages.rs`,
  `${RUST_DIR}/cli/cli.rs`,
  `${RUST_DIR}/cli/cli.provenance.json`,
] as const;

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
    `${RUST_SCHEMAS_DIR}/gh-wait.snapshot.schema.json`,
    `${CLI_DIR}/cli.parser.ts`,
    `${CLI_DIR}/cli.provenance.json`,
    `${CLI_DIR}/cli.schemas.ts`,
    `${CLI_DIR}/cli.types.ts`,
    ...RUST_ARTIFACTS,
  ]) {
    const dest = join(dir, rel);
    mkdirSync(dirname(dest), { recursive: true });
    cpSync(join(ROOT, rel), dest);
  }
  return dir;
}

function flipFirstByte(filePath: string): void {
  const bytes = Buffer.from(readFileSync(filePath));
  if (bytes.length === 0) {
    writeFileSync(filePath, Buffer.from([0x20]));
    return;
  }
  bytes[0] = bytes[0]! ^ 0x01;
  writeFileSync(filePath, bytes);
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
    expect(dockerfile).toContain(
      "wesley-parley-vous rust --ir ir.json --out out/rust/messages.rs",
    );
    expect(dockerfile).toContain(
      "wesley-cli generate spec/gh-wait-cli.graphql --target rust --out-dir out/rust/cli",
    );
    expect(dockerfile).not.toContain("--parley-vous");
  });

  test("manifest records generated Rust artifacts and each file exists on disk", () => {
    const manifest = JSON.parse(readFileSync(join(ROOT, MANIFEST), "utf8")) as {
      rust?: Record<string, string>;
    };
    expect(manifest.rust).toBeDefined();
    expect(Object.keys(manifest.rust ?? {}).sort()).toEqual(
      [...RUST_ARTIFACTS].sort(),
    );
    for (const rel of RUST_ARTIFACTS) {
      expect(existsSync(join(ROOT, rel)), rel).toBe(true);
    }
  });

  test("checkFresh flags 1-byte mutation, deletion, symlink, and unrecorded files under generated Rust outputs", () => {
    const cases: Array<{
      name: string;
      mutate: (dir: string) => void;
      expectedCode: string;
    }> = [
      {
        name: "1-byte mutation in generated messages.rs",
        mutate: (dir) => flipFirstByte(join(dir, RUST_DIR, "messages.rs")),
        expectedCode: "rust.stale",
      },
      {
        name: "1-byte mutation in generated cli/cli.rs",
        mutate: (dir) => flipFirstByte(join(dir, RUST_DIR, "cli", "cli.rs")),
        expectedCode: "rust.stale",
      },
      {
        name: "1-byte mutation in generated cli/cli.provenance.json",
        mutate: (dir) =>
          flipFirstByte(join(dir, RUST_DIR, "cli", "cli.provenance.json")),
        expectedCode: "rust.stale",
      },
      {
        name: "missing generated messages.rs",
        mutate: (dir) => rmSync(join(dir, RUST_DIR, "messages.rs")),
        expectedCode: "rust.missing",
      },
      {
        name: "unrecorded top-level Rust file",
        mutate: (dir) => {
          const path = join(dir, RUST_DIR, "rogue.rs");
          mkdirSync(dirname(path), { recursive: true });
          writeFileSync(path, "// rogue\n");
        },
        expectedCode: "rust.unrecorded",
      },
      {
        name: "unrecorded nested Rust file under cli/",
        mutate: (dir) => {
          const path = join(dir, RUST_DIR, "cli", "rogue.rs");
          mkdirSync(dirname(path), { recursive: true });
          writeFileSync(path, "// rogue\n");
        },
        expectedCode: "rust.unrecorded",
      },
      {
        name: "symlinked generated Rust file",
        mutate: (dir) => {
          const target = join(dir, RUST_DIR, "messages.rs");
          if (existsSync(target)) rmSync(target);
          mkdirSync(dirname(target), { recursive: true });
          symlinkSync(join(dir, SDL), target);
        },
        expectedCode: "rust.symlink",
      },
      {
        name: "1-byte mutation in mirrored Rust JSON Schema",
        mutate: (dir) =>
          flipFirstByte(
            join(dir, RUST_SCHEMAS_DIR, "gh-wait.snapshot.schema.json"),
          ),
        expectedCode: "rust_schema.stale",
      },
      {
        name: "missing mirrored Rust JSON Schema",
        mutate: (dir) =>
          rmSync(join(dir, RUST_SCHEMAS_DIR, "gh-wait.snapshot.schema.json")),
        expectedCode: "rust_schema.missing",
      },
      {
        name: "unrecorded file in mirrored Rust JSON Schema dir",
        mutate: (dir) =>
          writeFileSync(
            join(dir, RUST_SCHEMAS_DIR, "rogue.schema.json"),
            "{}\n",
          ),
        expectedCode: "rust_schema.unrecorded",
      },
      {
        name: "symlinked mirrored Rust JSON Schema",
        mutate: (dir) => {
          const target = join(
            dir,
            RUST_SCHEMAS_DIR,
            "gh-wait.snapshot.schema.json",
          );
          if (existsSync(target)) rmSync(target);
          symlinkSync(join(dir, SDL), target);
        },
        expectedCode: "rust_schema.symlink",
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

  test("writeGenerated refuses symlinked Rust destination without overwriting its target", () => {
    const dir = copyFixtureTree();
    try {
      const originalSdl = readFileSync(join(dir, SDL), "utf8");
      const messagesPath = join(dir, RUST_DIR, "messages.rs");
      rmSync(messagesPath);
      symlinkSync(join(dir, SDL), messagesPath);

      expect(() =>
        writeGenerated(dir, {
          sdl: readFileSync(join(dir, SDL)),
          cliSdl: readFileSync(join(dir, CLI_SDL)),
          dockerfile: readFileSync(join(dir, DOCKERFILE)),
          generators: {
            wesley: "0.3.0-alpha.4",
            wesleyParleyVous: "0.1.0-alpha.3",
            wesleyCliRev: "d64d694da7705982029a820ee00281ed28ab339c",
          },
          schemas: {
            [`${SCHEMAS_DIR}/gh-wait.snapshot.schema.json`]:
              Buffer.from("{}\n"),
          },
          typescript: Buffer.from("// ts\n"),
          cli: { [`${CLI_DIR}/cli.parser.ts`]: Buffer.from("// cli\n") },
          rust: {
            [`${RUST_DIR}/messages.rs`]: Buffer.from("// overwritten\n"),
          },
        }),
      ).toThrow(/symlink/);

      expect(readFileSync(join(dir, SDL), "utf8")).toBe(originalSdl);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("Dockerfile.npm copies crates/gh-wait-schema/schemas and src/generated before offline generate:check", () => {
    const dockerfileNpm = readFileSync(join(ROOT, "Dockerfile.npm"), "utf8");
    const copySchemasIdx = dockerfileNpm.indexOf(
      "COPY crates/gh-wait-schema/schemas ./crates/gh-wait-schema/schemas",
    );
    const copyIdx = dockerfileNpm.indexOf(
      "COPY crates/gh-wait-schema/src/generated ./crates/gh-wait-schema/src/generated",
    );
    const checkIdx = dockerfileNpm.indexOf(
      "bun run generate:check -- --offline",
    );
    expect(copySchemasIdx).toBeGreaterThan(-1);
    expect(copyIdx).toBeGreaterThan(-1);
    expect(checkIdx).toBeGreaterThan(copySchemasIdx);
    expect(checkIdx).toBeGreaterThan(copyIdx);
  });
});
