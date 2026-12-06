import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { compareContracts } from "./check-contract.mjs";

const SCRIPT = fileURLToPath(new URL("./check-contract.mjs", import.meta.url));
const FILES = {
  "contracts/v1/http.json": "{\n  \"a\": 1\n}\n",
  "contracts/v1/socket.json": "{}\n",
  "design/PROTOCOL.md": "# Protocolo\n\ntexto\n",
};

async function repository(t, files) {
  const root = await mkdtemp(path.join(tmpdir(), "keep-contract-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  for (const [name, content] of Object.entries(files)) {
    await mkdir(path.dirname(path.join(root, name)), { recursive: true });
    await writeFile(path.join(root, name), content);
  }
  return root;
}

test("iguais, mesmo com fim de linha diferente", async (t) => {
  const app = await repository(t, FILES);
  const crlf = Object.fromEntries(Object.entries(FILES).map(([name, text]) => [name, text.replaceAll("\n", "\r\n")]));
  assert.deepEqual(await compareContracts(app, await repository(t, crlf)), []);
});

test("aponta o que difere e o que falta em cada lado", async (t) => {
  const app = await repository(t, FILES);
  const { "contracts/v1/socket.json": _, ...rest } = FILES;
  const peek = await repository(t, {
    ...rest,
    "design/PROTOCOL.md": "# Protocolo\n\noutro texto\n",
    "contracts/v1/extra.json": "{}\n",
  });
  assert.deepEqual(await compareContracts(app, peek), [
    "contracts/v1/extra.json: falta no app",
    "contracts/v1/socket.json: falta no servidor",
    "design/PROTOCOL.md: conteúdo diferente",
  ]);
});

test("um arquivo ausente dos dois lados não passa", async (t) => {
  const { "design/PROTOCOL.md": _, ...files } = FILES;
  const problems = await compareContracts(await repository(t, files), await repository(t, files));
  assert.deepEqual(problems, ["design/PROTOCOL.md: falta nos dois"]);
});

test("a linha de comando sai com 0 ou 1, apontando o que difere", async (t) => {
  // O app comparado é o próprio repositório do script: uma cópia dele é igual.
  const root = path.resolve(path.dirname(SCRIPT), "..");
  const names = (await readdir(path.join(root, "contracts/v1"))).map((name) => `contracts/v1/${name}`);
  names.push("design/PROTOCOL.md");
  const copy = {};
  for (const name of names) copy[name] = await readFile(path.join(root, name), "utf8");
  const peek = await repository(t, copy);
  const run = (...args) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8" });

  assert.equal(run(peek).status, 0);

  await writeFile(path.join(peek, "design/PROTOCOL.md"), "outro\n");
  const different = run(peek);
  assert.equal(different.status, 1);
  assert.match(different.stderr, /design\/PROTOCOL\.md: conteúdo diferente/);

  // Sem como comparar não é "diferente": outro código.
  assert.equal(run().status, 2);
  assert.match(run().stderr, /Uso:/);
  assert.equal(run(path.join(peek, "nao-existe")).status, 2);
});
