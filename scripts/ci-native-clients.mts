/** Transfer the image producer's exact Nix client closure to its acceptance job. */
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { constants, createReadStream, createWriteStream } from "node:fs";
import {
  access,
  appendFile,
  lstat,
  mkdir,
  readFile,
  writeFile,
} from "node:fs/promises";
import { isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { pipeline } from "node:stream/promises";
import { createGzip, createGunzip } from "node:zlib";

export interface Manifest {
  schema: 1;
  revision: string;
  backend: string;
  front: string;
  closureSha256: string;
}
export type Expected = Pick<Manifest, "revision" | "backend" | "front">;
const storePath = /^\/nix\/store\/[a-z0-9]{32}-[A-Za-z0-9+._?=-]+$/;
const hex = (text: unknown, length: number): text is string =>
  typeof text === "string" && new RegExp(`^[a-f0-9]{${length}}$`).test(text);

export function manifest(value: unknown): Manifest {
  if (value === null || typeof value !== "object" || Array.isArray(value))
    throw new Error("Invalid native-client manifest");
  const row = value as Record<string, unknown>;
  if (
    Object.keys(row).sort().join(",") !==
      "backend,closureSha256,front,revision,schema" ||
    row.schema !== 1 ||
    !hex(row.revision, 40) ||
    !hex(row.closureSha256, 64) ||
    typeof row.backend !== "string" ||
    !storePath.test(row.backend) ||
    typeof row.front !== "string" ||
    !storePath.test(row.front)
  )
    throw new Error("Invalid native-client manifest");
  return row as unknown as Manifest;
}

async function digest(file: string): Promise<string> {
  const stat = await lstat(file);
  if (!stat.isFile() || stat.isSymbolicLink())
    throw new Error("Native-client archive must be a regular file");
  const hash = createHash("sha256");
  for await (const bytes of createReadStream(file)) hash.update(bytes);
  return hash.digest("hex");
}

export async function verify(
  directory: string,
  expected: Expected,
  producerDigest: string,
): Promise<Manifest> {
  if (!hex(producerDigest, 64))
    throw new Error("Missing producer native-client manifest digest");
  const description = join(directory, "manifest.json");
  const stat = await lstat(description);
  if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 16 * 1024)
    throw new Error("Invalid native-client manifest file");
  const bytes = await readFile(description);
  if (
    bytes.length > 16 * 1024 ||
    createHash("sha256").update(bytes).digest("hex") !== producerDigest
  )
    throw new Error("Native-client producer manifest digest mismatch");
  const value = manifest(JSON.parse(bytes.toString("utf8")));
  if (
    value.revision !== expected.revision ||
    value.backend !== expected.backend ||
    value.front !== expected.front
  ) {
    throw new Error(
      "Native-client artifact does not match this source and evaluated outputs",
    );
  }
  if ((await digest(join(directory, "closure.nar.gz"))) !== value.closureSha256)
    throw new Error("Native-client closure digest mismatch");
  return value;
}

function capture(program: string, args: string[]): string {
  return execFileSync(program, args, {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  }).trim();
}

function run(program: string, args: string[]): void {
  execFileSync(program, args, { stdio: "inherit" });
}

function expected(): Expected {
  return {
    revision: capture("git", ["rev-parse", "HEAD"]),
    backend: capture("nix", ["eval", "--raw", ".#backendNativeCli.outPath"]),
    front: capture("nix", ["eval", "--raw", ".#rustFront.outPath"]),
  };
}

function closure(paths: Expected): string[] {
  const found = capture("nix-store", [
    "--query",
    "--requisites",
    paths.backend,
    paths.front,
  ]).split(/\r?\n/);
  if (!found.length || found.some((path) => !storePath.test(path)))
    throw new Error("Invalid native-client closure paths");
  return found;
}

function exited(child: ReturnType<typeof spawn>): Promise<void> {
  return new Promise((yes, no) => {
    child.once("error", no);
    child.once("exit", (code, signal) =>
      code === 0
        ? yes()
        : no(new Error(`Nix client transfer failed: ${code ?? signal}`)),
    );
  });
}

export async function exportClosure(
  file: string,
  paths: string[],
): Promise<void> {
  const child = spawn("nix-store", ["--export", ...paths], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  try {
    await Promise.all([
      exited(child),
      pipeline(
        child.stdout!,
        createGzip(),
        createWriteStream(file, { flags: "wx", mode: 0o600 }),
      ),
    ]);
  } catch (error) {
    child.kill("SIGTERM");
    throw error;
  }
}

export async function importClosure(file: string): Promise<void> {
  const child = spawn("nix-store", ["--import"], {
    stdio: ["pipe", "inherit", "inherit"],
  });
  try {
    await Promise.all([
      exited(child),
      pipeline(createReadStream(file), createGunzip(), child.stdin!),
    ]);
  } catch (error) {
    child.kill("SIGTERM");
    throw error;
  }
}

export async function main(args: string[]): Promise<void> {
  const [mode, supplied, ...extra] = args;
  if (
    !["export", "import"].includes(mode ?? "") ||
    !supplied ||
    !isAbsolute(supplied) ||
    extra.length ||
    process.platform !== "linux"
  ) {
    throw new Error(
      "Expected export|import ABSOLUTE_DIRECTORY on a Linux Nix runner",
    );
  }
  const directory = resolve(supplied);
  const paths = expected();
  if (mode === "export") {
    await mkdir(directory, { mode: 0o700 });
    // Querying the existing closure fails if the producer did not build these outputs.
    const dependencies = closure(paths);
    await exportClosure(join(directory, "closure.nar.gz"), dependencies);
    const description = manifest({
      schema: 1,
      ...paths,
      closureSha256: await digest(join(directory, "closure.nar.gz")),
    });
    await writeFile(
      join(directory, "manifest.json"),
      JSON.stringify(description, null, 2) + "\n",
      { flag: "wx", mode: 0o600 },
    );
  } else {
    await verify(
      directory,
      paths,
      process.env.REVERIE_NATIVE_CLIENT_MANIFEST_SHA256 ?? "",
    );
    // Keep Nix's normal import/signature policy. There is no build fallback or trust override.
    await importClosure(join(directory, "closure.nar.gz"));
  }
  run("nix-store", ["--verify-path", ...closure(paths)]);
  await access(join(paths.backend, "bin/reverie-backend"), constants.X_OK);
  await access(join(paths.backend, "lib/owner-sessions.node"), constants.R_OK);
  await access(join(paths.front, "bin/reverie-front"), constants.X_OK);
  if (mode === "export" && process.env.GITHUB_OUTPUT) {
    await appendFile(
      process.env.GITHUB_OUTPUT,
      `manifest-sha256=${await digest(join(directory, "manifest.json"))}\n`,
    );
  }
  console.log(JSON.stringify({ mode, ...paths }));
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(String(error));
    process.exitCode = 1;
  });
}
