import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { manifest, verify } from "./ci-native-clients.mts";

const expected = {
  revision: "a".repeat(40),
  backend: "/nix/store/" + "a".repeat(32) + "-backend",
  front: "/nix/store/" + "b".repeat(32) + "-front",
};

async function fixture(
  run: (directory: string, producerDigest: string) => Promise<void>,
) {
  const directory = await mkdtemp(join(tmpdir(), "native-client-proof-"));
  try {
    const bytes = Buffer.from(
      "synthetic closure bytes; Nix import remains outside this unit fixture",
    );
    await writeFile(join(directory, "closure.nar.gz"), bytes);
    await writeFile(
      join(directory, "manifest.json"),
      JSON.stringify({
        schema: 1,
        ...expected,
        closureSha256: createHash("sha256").update(bytes).digest("hex"),
      }),
    );
    await run(
      directory,
      createHash("sha256")
        .update(await readFile(join(directory, "manifest.json")))
        .digest("hex"),
    );
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

test("source and both evaluated outputs must match before an archive can be imported", async () => {
  await fixture(async (directory, producerDigest) => {
    assert.equal(
      (await verify(directory, expected, producerDigest)).revision,
      expected.revision,
    );
    await assert.rejects(
      verify(
        directory,
        { ...expected, revision: "c".repeat(40) },
        producerDigest,
      ),
      /does not match/,
    );
    await assert.rejects(
      verify(
        directory,
        { ...expected, front: expected.backend },
        producerDigest,
      ),
      /does not match/,
    );
    await assert.rejects(
      verify(
        directory,
        { ...expected, backend: expected.front },
        producerDigest,
      ),
      /does not match/,
    );
  });
});

test("changed archive bytes refuse before Nix sees the artifact", async () => {
  await fixture(async (directory, producerDigest) => {
    await writeFile(join(directory, "closure.nar.gz"), "changed");
    await assert.rejects(
      verify(directory, expected, producerDigest),
      /digest mismatch/,
    );
  });
});

test("unknown manifest fields, foreign paths and malformed identities refuse", () => {
  const good = { schema: 1, ...expected, closureSha256: "0".repeat(64) };
  assert.throws(() => manifest({ ...good, buildFallback: true }), /Invalid/);
  assert.throws(
    () => manifest({ ...good, backend: "/tmp/other-client" }),
    /Invalid/,
  );
  assert.throws(
    () => manifest({ ...good, revision: "not-a-revision" }),
    /Invalid/,
  );
  assert.throws(() => manifest({ ...good, closureSha256: "short" }), /Invalid/);
});

test("replacement manifest and archive must match the producer receipt", async () => {
  await fixture(async (directory, producerDigest) => {
    const bytes = Buffer.from("replacement closure");
    await writeFile(join(directory, "closure.nar.gz"), bytes);
    await writeFile(
      join(directory, "manifest.json"),
      JSON.stringify({
        schema: 1,
        ...expected,
        closureSha256: createHash("sha256").update(bytes).digest("hex"),
      }),
    );
    await assert.rejects(
      verify(directory, expected, producerDigest),
      /producer manifest digest mismatch/,
    );
    await assert.rejects(verify(directory, expected, ""), /Missing producer/);
  });
});
