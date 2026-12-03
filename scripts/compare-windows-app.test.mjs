// node --test scripts/compare-windows-app.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const TOOL = fileURLToPath(new URL("compare-windows-app.mjs", import.meta.url));
const GIT = process.env.KEEP_GIT || "git";
const ROOT = mkdtempSync(join(tmpdir(), "keep-compare-"));
after(() => rmSync(ROOT, { recursive: true, force: true }));

let made = 0;
const folder = (label) => {
  const path = join(ROOT, `${label}-${++made}`);
  mkdirSync(path);
  return path;
};

const git = (repo, ...args) => execFileSync(GIT, ["-C", repo, ...args], { encoding: "utf8" }).trim();

/** A repository with one commit holding these files. */
function repository(files, executable = []) {
  const repo = folder("repo");
  git(repo, "init", "-q", "-b", "main");
  for (const [key, value] of [["user.name", "Teste"], ["user.email", "teste@keep.invalid"], ["core.autocrlf", "false"]]) {
    git(repo, "config", key, value);
  }
  for (const [path, content] of Object.entries(files)) {
    const full = join(repo, path);
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, content);
  }
  git(repo, "add", "-A");
  for (const path of executable) git(repo, "update-index", "--chmod=+x", path);
  git(repo, "commit", "-q", "-m", "arquivos");
  return { repo, commit: git(repo, "rev-parse", "HEAD") };
}

/** The same files as the app and, under windows-app/, as the copy kept elsewhere. */
function pair(app, copy, options = {}) {
  const inside = Object.fromEntries(Object.entries(copy).map(([path, content]) => [`windows-app/${path}`, content]));
  return {
    app: repository(app, options.appExecutable),
    copy: repository({ "package.json": "{}", ...inside })
  };
}

function run({ app, copy }, extra = [], changes = {}, env = process.env) {
  const out = changes.out ?? folder("out");
  const options = {
    "--copy-repo": copy.repo,
    "--copy-ref": copy.commit,
    "--app-repo": app.repo,
    "--app-ref": app.commit,
    "--out": out,
    ...changes
  };
  delete options.out;
  const args = [TOOL, ...Object.entries(options).flat(), ...extra];
  const result = spawnSync(process.execPath, args, { encoding: "utf8", env });
  const file = join(out, "comparacao.json");
  return {
    status: result.status,
    output: result.stdout + result.stderr,
    out,
    report: existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : null
  };
}

const kinds = (list) => list.map(({ path, kind, note }) => [path, kind, note ?? ""]).sort();

test("equal trees report no difference, even in strict mode", () => {
  const files = { "README.md": "Keep\n", "app/src/main.rs": "fn main() {}\n" };
  const result = run(pair(files, files), ["--strict"]);
  assert.equal(result.status, 0, result.output);
  assert.deepEqual(result.report.differences, []);
  assert.equal(result.report.equal, 2);
});

test("missing, added, changed and binary files are all listed", () => {
  const repos = pair(
    {
      "same.txt": "a",
      "only app.txt": "b",
      "pasta com espaço/mudou.txt": "novo",
      "icone.ico": Buffer.from([0, 1, 2, 3]),
      "make.ps1": "x"
    },
    {
      "same.txt": "a",
      "só na cópia.txt": "c",
      "pasta com espaço/mudou.txt": "velho",
      "icone.ico": Buffer.from([0, 1, 2, 4]),
      "make.ps1": "x"
    },
    { appExecutable: ["make.ps1"] }
  );
  const result = run(repos);
  assert.equal(result.status, 0, result.output);
  assert.deepEqual(kinds(result.report.differences), [
    ["icone.ico", "changed", "binary"],
    ["make.ps1", "changed", "mode"],
    ["only app.txt", "missing-in-copy", ""],
    ["pasta com espaço/mudou.txt", "changed", ""],
    ["só na cópia.txt", "only-in-copy", ""]
  ]);
  assert.equal(result.report.equal, 1);
  assert.equal(run(repos, ["--strict"]).status, 1);
});

test("a difference only in line endings is still a difference", () => {
  const result = run(pair({ "a.txt": "um\ndois\n" }, { "a.txt": "um\r\ndois\r\n" }), ["--strict"]);
  assert.equal(result.status, 1, result.output);
  assert.deepEqual(kinds(result.report.differences), [["a.txt", "changed", "line-endings"]]);
});

test("files outside the prefix and files not committed are ignored", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  writeFileSync(join(repos.app.repo, "solto.txt"), "não versionado");
  writeFileSync(join(repos.copy.repo, "windows-app", "a.txt"), "mudança não versionada");
  const result = run(repos, ["--strict"]);
  assert.equal(result.status, 0, result.output);
});

test("a justified difference stays in the report, with its reason", () => {
  const repos = pair({ "a.txt": "a", "ci/x.yml": "x", "ci/y.yml": "y" }, { "a.txt": "a" });
  const allow = join(folder("allow"), "allow.json");
  writeFileSync(allow, JSON.stringify([
    { path: "ci/", reason: "o CI é só do app" },
    { path: "nada.txt", reason: "não existe mais" }
  ]));
  const result = run(repos, ["--strict", "--allow", allow]);
  assert.equal(result.status, 0, result.output);
  assert.deepEqual(result.report.differences, []);
  assert.deepEqual(
    result.report.justified.map(({ path, reason }) => [path, reason]).sort(),
    [["ci/x.yml", "o CI é só do app"], ["ci/y.yml", "o CI é só do app"]]
  );
  assert.deepEqual(result.report.unusedJustifications.map(({ path }) => path), ["nada.txt"]);
  const text = readFileSync(join(result.out, "comparacao.md"), "utf8");
  assert.match(text, /ci\/x\.yml.*Só no app.*o CI é só do app/);
  assert.match(text, /nada\.txt/);
});

test("a justification without a reason is refused", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "b" });
  const allow = join(folder("allow"), "allow.json");
  for (const content of ['[{"path":"a.txt"}]', '[{"path":"a.txt","reason":"  "}]', '{"path":"a.txt"}', "não é JSON"]) {
    writeFileSync(allow, content);
    const result = run(repos, ["--allow", allow]);
    assert.equal(result.status, 2, content);
    assert.equal(result.report, null, content);
  }
});

test("duplicate justifications are rejected explicitly", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "b" });
  const allow = join(folder("allow"), "allow.json");
  writeFileSync(allow, JSON.stringify([{ path: "a.txt", reason: "um" }, { path: "a.txt", reason: "dois" }]));
  const result = run(repos, ["--allow", allow]);
  assert.equal(result.status, 2);
  assert.match(result.output, /repetida.*a\.txt/i);
});

test("does not inherit an object directory from a different repository", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  const unrelated = repository({ "b.txt": "b" });
  const env = { ...process.env, GIT_OBJECT_DIRECTORY: join(unrelated.repo, ".git", "objects") };
  const result = run(repos, [], {}, env);
  assert.equal(result.status, 0, result.output);
  assert.equal(result.report.equal, 1);
});

test("does not print credentials included in an invalid remote argument", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  const result = run(repos, [], {
    "--app-repo": "https://inventado:segredo-sintetico@127.0.0.1:1/repo.git",
    "--app-ref": "não~é~uma~tag"
  });
  assert.equal(result.status, 2);
  assert.doesNotMatch(result.output, /segredo-sintetico/);
});

test("a tag is accepted and its commit recorded", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  git(repos.app.repo, "tag", "-a", "v1.0.0", "-m", "v1");
  const result = run(repos, [], { "--app-ref": "v1.0.0" });
  assert.equal(result.status, 0, result.output);
  assert.equal(result.report.app.ref, "v1.0.0");
  assert.equal(result.report.app.commit, repos.app.commit);
  assert.equal(result.report.copy.commit, repos.copy.commit);
  const text = readFileSync(join(result.out, "comparacao.md"), "utf8");
  assert.ok(text.includes(repos.app.commit) && text.includes(repos.copy.commit));
});

test("a branch, a short commit or an unknown tag is refused", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  for (const ref of ["main", "HEAD", repos.app.commit.slice(0, 8), "v9.9.9", "0".repeat(40)]) {
    const result = run(repos, [], { "--app-ref": ref });
    assert.equal(result.status, 2, `${ref}: ${result.output}`);
    assert.equal(result.report, null, ref);
  }
});

test("a branch with a tag-shaped name cannot stand in for a tag", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  git(repos.app.repo, "branch", "refs/tags/v1.0.0");
  for (const origin of [repos.app.repo, pathToFileURL(repos.app.repo).href]) {
    const result = run(repos, [], { "--app-repo": origin, "--app-ref": "v1.0.0" });
    assert.equal(result.status, 2, result.output);
    assert.equal(result.report, null);
  }
});

test("distinguishes links from regular files and shows accompanying mode changes", () => {
  const repos = pair({ "link.txt": "target.txt", "script": "a" }, { "link.txt": "target.txt", "script": "b" }, {
    appExecutable: ["script"]
  });
  const linked = git(repos.copy.repo, "rev-parse", "HEAD:windows-app/link.txt");
  git(repos.copy.repo, "update-index", "--cacheinfo", `120000,${linked},windows-app/link.txt`);
  git(repos.copy.repo, "commit", "-q", "-m", "link");
  repos.copy.commit = git(repos.copy.repo, "rev-parse", "HEAD");
  const result = run(repos);
  assert.equal(result.status, 0, result.output);
  assert.deepEqual(kinds(result.report.differences), [["link.txt", "changed", "type"], ["script", "changed", ""]]);
  assert.match(readFileSync(join(result.out, "comparacao.md"), "utf8"), /`script` — 100755 → 100644/);
});

test("an unavailable origin is an error and removes an older report", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  const { out } = run(repos);
  const gone = join(ROOT, "não existe");
  for (const repo of [gone, pathToFileURL(gone).href]) {
    const result = run(repos, [], { "--copy-repo": repo, out });
    assert.equal(result.status, 2, result.output);
    assert.equal(result.report, null);
    assert.equal(existsSync(join(out, "comparacao.md")), false);
  }
});

test("a prefix with no files is an error, not a result", () => {
  const result = run(pair({ "a.txt": "a" }, { "a.txt": "a" }), [], { "--prefix": "outra-pasta/" });
  assert.equal(result.status, 2, result.output);
  assert.equal(result.report, null);
});

test("an origin given as an address is fetched without a checkout", () => {
  const repos = pair({ "a.txt": "a", "b.txt": "b" }, { "a.txt": "a" });
  git(repos.app.repo, "tag", "v1.0.0");
  const result = run(repos, [], {
    "--copy-repo": pathToFileURL(repos.copy.repo).href,
    "--app-repo": pathToFileURL(repos.app.repo).href,
    "--app-ref": "v1.0.0"
  });
  assert.equal(result.status, 0, result.output);
  assert.deepEqual(kinds(result.report.differences), [["b.txt", "missing-in-copy", ""]]);
});

/** Runs git with these bytes as input, to build objects no checkout could make. */
const gitWith = (repo, input, ...args) => execFileSync(GIT, ["-C", repo, ...args], { input, encoding: "utf8" }).trim();
const blob = (repo, content) => gitWith(repo, content, "hash-object", "-w", "--stdin");
const tree = (repo, entries) =>
  gitWith(
    repo,
    Buffer.concat(entries.map(([mode, type, id, name]) =>
      Buffer.concat([Buffer.from(`${mode} ${type} ${id}\t`), Buffer.from(name), Buffer.from([0])])
    )),
    "mktree",
    "-z"
  );
const commitOf = (repo, id) => git(repo, "commit-tree", "-m", "árvore", id);

/** The copy repository with exactly this tree as windows-app/. */
function copyOf(repos, inside) {
  const root = tree(repos.copy.repo, [["040000", "tree", inside, "windows-app"]]);
  return { ...repos, copy: { repo: repos.copy.repo, commit: commitOf(repos.copy.repo, root) } };
}

const section = (text, title) => text.split("\n## ").find((part) => part.startsWith(title)) ?? "";

test("the Markdown puts each difference in its section", () => {
  const result = run(pair(
    { "only app.txt": "b", "pasta com espaço/mudou.txt": "novo", "icone.ico": Buffer.from([0, 1]) },
    { "só na cópia.txt": "c", "pasta com espaço/mudou.txt": "velho", "icone.ico": Buffer.from([0, 2]) }
  ));
  const text = readFileSync(join(result.out, "comparacao.md"), "utf8");
  assert.ok(section(text, "Só no app").includes("`only app.txt`"), text);
  assert.ok(section(text, "Só na cópia").includes("`só na cópia.txt`"), text);
  assert.ok(section(text, "Alterados").includes("`pasta com espaço/mudou.txt`"), text);
  assert.match(section(text, "Alterados"), /`icone\.ico` — arquivo binário/);
});

test("a folder inside a repository is refused", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  const result = run(repos, [], { "--copy-repo": join(repos.copy.repo, "windows-app") });
  assert.equal(result.status, 2, result.output);
  assert.match(result.output, /raiz/);
});

test("a replaced object cannot pass for the real one", () => {
  const repos = pair({ "a.txt": "app" }, { "a.txt": "outra coisa" });
  const { repo } = repos.copy;
  const same = tree(repo, [["100644", "blob", blob(repo, "app"), "a.txt"]]);
  git(repo, "replace", git(repo, "rev-parse", "HEAD:windows-app"), same);
  const result = run(repos, ["--strict"]);
  assert.equal(result.status, 1, result.output);
  assert.deepEqual(kinds(result.report.differences), [["a.txt", "changed", ""]]);
});

test("names that are not UTF-8 are refused instead of merged", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  const { repo } = repos.copy;
  const inside = tree(repo, [
    ["100644", "blob", blob(repo, "um"), Buffer.from([0x66, 0xe9])],
    ["100644", "blob", blob(repo, "dois"), Buffer.from([0x66, 0xea])]
  ]);
  const result = run(copyOf(repos, inside));
  assert.equal(result.status, 2, result.output);
  assert.equal(result.report, null);
  assert.match(result.output, /UTF-8/);
});

test("a path listed twice is refused", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  const { repo } = repos.copy;
  const entry = (content) =>
    Buffer.concat([Buffer.from("100644 a.txt\0"), Buffer.from(blob(repo, content), "hex")]);
  const inside = gitWith(
    repo,
    Buffer.concat([entry("diferente"), entry("a")]),
    "hash-object", "-t", "tree", "--literally", "-w", "--stdin"
  );
  const result = run(copyOf(repos, inside), ["--strict"]);
  assert.equal(result.status, 2, result.output);
  assert.equal(result.report, null);
});

test("a missing object is an error and runs nothing configured in the origin", () => {
  const repos = pair({ "a.txt": "app" }, { "a.txt": "cópia" });
  const { repo } = repos.copy;
  const marker = join(folder("marker"), "executou").replaceAll("\\", "/");
  const id = git(repo, "rev-parse", "HEAD:windows-app/a.txt");
  rmSync(join(repo, ".git", "objects", id.slice(0, 2), id.slice(2)), { force: true });
  for (const [key, value] of [
    ["core.repositoryformatversion", "1"],
    ["extensions.partialClone", "origin"],
    ["remote.origin.url", repos.app.repo],
    ["remote.origin.promisor", "true"],
    ["remote.origin.uploadpack", `echo x > '${marker}'; false`]
  ]) {
    git(repo, "config", key, value);
  }
  const result = run(repos);
  assert.equal(result.status, 2, result.output);
  assert.equal(existsSync(marker), false, "a ferramenta executou um comando da origem");
});

test("a usage error also removes an older report", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  for (const [extra, changes] of [[["--estrito"], {}], [[], { "--app-ref": "" }]]) {
    const { out } = run(repos);
    const result = run(repos, extra, { ...changes, out });
    assert.equal(result.status, 2, result.output);
    assert.equal(existsSync(join(out, "comparacao.json")), false);
    assert.equal(existsSync(join(out, "comparacao.md")), false);
  }
  const { out } = run(repos);
  assert.equal(spawnSync(process.execPath, [TOOL, `--out=${out}`]).status, 2);
  assert.equal(existsSync(join(out, "comparacao.json")), false);
});

test("a justification file is never deleted as if it were a report", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "b" });
  const out = folder("out");
  const allow = join(out, "comparacao.json");
  writeFileSync(allow, '[{"path":"a.txt","reason":"de propósito"}]');
  const result = run(repos, ["--allow", allow], { out });
  assert.equal(result.status, 2, result.output);
  assert.equal(readFileSync(allow, "utf8"), '[{"path":"a.txt","reason":"de propósito"}]');
});

test("a name cannot break the Markdown and hide what follows", () => {
  const repos = pair({ "a.txt": "app" }, { "a.txt": "cópia" });
  const { repo } = repos.copy;
  const inside = tree(repo, [
    ["100644", "blob", blob(repo, "x"), "0`\n<!--"],
    ["100644", "blob", blob(repo, "cópia"), "a.txt"]
  ]);
  const result = run(copyOf(repos, inside));
  assert.equal(result.status, 0, result.output);
  const text = readFileSync(join(result.out, "comparacao.md"), "utf8");
  assert.doesNotMatch(text, /<!--/);
  assert.ok(section(text, "Só na cópia").includes("`0\\u0060\\u000a\\u003c!--`"), text);
  assert.ok(section(text, "Alterados").includes("`a.txt`"), text);
});

test("missing or unknown options are an error", () => {
  const repos = pair({ "a.txt": "a" }, { "a.txt": "a" });
  assert.equal(spawnSync(process.execPath, [TOOL]).status, 2);
  assert.equal(run(repos, ["--estrito"]).status, 2);
});
