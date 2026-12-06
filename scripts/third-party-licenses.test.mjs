// O script de licenças com um `cargo metadata` inventado: sem rede e sem o registro.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./third-party-licenses.ps1", import.meta.url));
const options = { skip: process.platform !== "win32" && "o script é do Windows" };

// De onde o script tira cada texto canônico.
const DONORS = {
  serde: { "LICENSE-APACHE": "Apache License\nVersion 2.0, January 2004\n\nEND OF TERMS AND CONDITIONS\n" },
  "error-code": { LICENSE: "Boost Software License - Version 1.0\n\ntexto BSL\n" },
  epaint_default_fonts: {
    "fonts/OFL.txt": "SIL OPEN FONT LICENSE Version 1.1\n",
    "fonts/UFL.txt": "UBUNTU FONT LICENCE Version 1.0\n",
    "fonts/outra-fonte.txt": "Copyright da outra fonte\n"
  }
};
const LICENSES = {
  serde: "MIT OR Apache-2.0",
  "error-code": "BSL-1.0",
  epaint_default_fonts: "(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0"
};

function generate(t, extra) {
  const root = mkdtempSync(join(tmpdir(), "keep-licencas-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const entries = [...Object.entries(DONORS).map(([name, files]) => ({ name, license: LICENSES[name], files })), ...extra];
  const packages = entries.map(({ name, license, authors = [], files = {} }) => {
    const folder = join(root, name);
    for (const [file, text] of Object.entries({ "Cargo.toml": "", ...files })) {
      mkdirSync(dirname(join(folder, file)), { recursive: true });
      writeFileSync(join(folder, file), text);
    }
    return { name, version: "1.0.0", license, authors, source: "registry", manifest_path: join(folder, "Cargo.toml") };
  });
  const metadata = join(root, "metadata.json");
  writeFileSync(metadata, JSON.stringify({ packages }));
  const output = join(root, "saida.txt");
  const args = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "RemoteSigned", "-File", SCRIPT];
  const run = spawnSync("powershell.exe", [...args, "-Output", output, "-Metadata", metadata], { encoding: "utf8" });
  return { run, output };
}

/** O bloco em que o pacote aparece: a lista de nomes e o texto. */
function block(text, name) {
  const found = text.split("=".repeat(78)).filter((part) => part.includes(`\n${name} 1.0.0 `));
  assert.equal(found.length, 1, name);
  return found[0];
}

test("pacote sem arquivo recebe o texto da licença e os autores", options, (t) => {
  const { run, output } = generate(t, [
    { name: "dupla", license: "MIT/Apache-2.0", authors: ["Ana <ana@example.com>", "Bia"] },
    { name: "apache", license: "Apache-2.0" },
    { name: "boost", license: "BSL-1.0", authors: ["Caio"] }
  ]);
  assert.equal(run.status, 0, run.stderr);
  const text = readFileSync(output, "utf8");

  const dual = block(text, "dupla");
  assert.match(dual, /Permission is hereby granted, free of charge/);
  assert.match(dual, /dupla 1\.0\.0 \(MIT\/Apache-2\.0\); autores: Ana <ana@example\.com>, Bia/);
  assert.match(block(text, "apache"), /END OF TERMS AND CONDITIONS/);
  assert.match(block(text, "boost"), /texto BSL/);
  assert.match(block(text, "boost"), /autores: Caio/);
  assert.doesNotMatch(text, /sem arquivo de licença no pacote/);

  const fonts = block(text, "epaint_default_fonts");
  for (const part of [/Permission is hereby granted/, /SIL OPEN FONT/, /UBUNTU FONT/, /Copyright da outra fonte/]) {
    assert.match(fonts, part);
  }
});

test("a pasta LICENSES é a licença do pacote, com o copyright dele", options, (t) => {
  for (const folder of ["LICENSES", "licenses"]) {
    const { run, output } = generate(t, [
      {
        name: "empasta",
        license: "MIT OR Apache-2.0",
        authors: ["Ana"],
        files: { [`${folder}/MIT.txt`]: "Copyright (c) 2017 Ana\n", [`${folder}/Apache-2.0.txt`]: "Apache da pasta\n" }
      }
    ]);
    assert.equal(run.status, 0, run.stderr);
    const found = block(readFileSync(output, "utf8"), "empasta");
    assert.match(found, /Copyright \(c\) 2017 Ana/);
    assert.match(found, /Apache da pasta/);
    assert.doesNotMatch(found, /Sem arquivo de licença no pacote/);
  }
});

const UNKNOWN = [
  "GPL-3.0-only",
  "MIT AND GPL-3.0-only",
  // Parênteses que o script não lê por inteiro: nenhuma parte pode ser ignorada.
  "((MIT OR Apache-2.0) AND GPL-3.0-only)",
  "MIT OR (Apache-2.0 AND GPL-3.0-only)",
  null
];

for (const license of UNKNOWN) {
  test(`falha sem texto conhecido: ${license}`, options, (t) => {
    const { run } = generate(t, [{ name: "estranha", license }]);
    assert.notEqual(run.status, 0);
    assert.match(run.stderr, /estranha 1\.0\.0/);
  });
}
