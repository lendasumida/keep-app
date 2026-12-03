// Compara a cópia do app guardada em outro repositório (pasta windows-app/) com o app.
// Só lê as árvores do Git: não faz checkout, não copia e não executa nada das origens.
// Uso e códigos de saída: design/WINDOWS-APP-SYNC.md

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

const GIT = process.env.KEEP_GIT || "git";
const USAGE = `Uso: node scripts/compare-windows-app.mjs --copy-repo <pasta|endereço> --copy-ref <commit|tag>
  --app-repo <pasta|endereço> --app-ref <commit|tag> --out <pasta>
  [--prefix windows-app/] [--allow <arquivo.json>] [--strict]`;
const KINDS = {
  "missing-in-copy": "Só no app (faltam na cópia)",
  "only-in-copy": "Só na cópia",
  changed: "Alterados"
};
const NOTES = {
  binary: "arquivo binário",
  "line-endings": "só o fim de linha",
  mode: "só a permissão do arquivo",
  type: "tipo de entrada diferente"
};

function git(dir, ...args) {
  // Sem pedir senha e sem herdar o repositório de quem chamou. Um objeto ausente não é
  // baixado: isso rodaria comandos da configuração da origem.
  const env = { ...process.env, GIT_TERMINAL_PROMPT: "0", GCM_INTERACTIVE: "never", GIT_NO_LAZY_FETCH: "1" };
  const local = /^(GIT_(DIR|WORK_TREE|COMMON_DIR|OBJECT_DIRECTORY|ALTERNATE_OBJECT_DIRECTORIES|INDEX_FILE|NAMESPACE|SHALLOW_FILE|GRAFT_FILE|QUARANTINE_PATH|PREFIX|IMPLICIT_WORK_TREE|CONFIG_PARAMETERS|CONFIG_COUNT)|GIT_CONFIG_(KEY|VALUE)_\d+)$/i;
  for (const key of Object.keys(env)) if (local.test(key)) delete env[key];
  // `git replace` trocaria o conteúdo mantendo o commit anotado no relatório.
  const all = ["--no-replace-objects", "-C", dir, ...args];
  try {
    return execFileSync(GIT, all, { env, stdio: "pipe", maxBuffer: 256 * 1024 * 1024 });
  } catch (error) {
    if (error.code === "ENOENT") throw new Error("Git não encontrado. Defina KEEP_GIT com o caminho do git.");
    throw new Error(`git ${args[0]} falhou${error.status ? ` (código ${error.status})` : ""}.`);
  }
}

/** A origem exibida nunca inclui usuário, senha, parâmetros ou fragmento de uma URL. */
function shownOrigin(repo) {
  if (!repo.includes("://")) return repo.replace(/^[^/@]+@(?=[\w.-]+:)/, "");
  try {
    const url = new URL(repo);
    url.username = "";
    url.password = "";
    url.search = "";
    url.hash = "";
    return url.href;
  } catch {
    return "(endereço remoto inválido)";
  }
}

/** Abre uma origem e devolve a pasta onde ler e o commit exato de `ref`. */
function open(repo, ref, scratch) {
  const isCommit = /^[0-9a-f]{40}$/i.test(ref);
  const wanted = isCommit ? ref.toLowerCase() : `refs/tags/${ref.replace(/^refs\/tags\//, "")}`;
  const label = shownOrigin(repo);
  const refused = `"${ref}" não é um commit completo nem uma tag em ${label}.`;
  // Um ramo muda com o tempo, e "v1~1" apontaria outro commit: nenhum dos dois é aceito.
  if (!isCommit) {
    try {
      git(scratch, "check-ref-format", wanted);
    } catch {
      throw new Error(refused);
    }
  }
  let dir;
  let spec = wanted;
  if (existsSync(repo) && statSync(repo).isDirectory()) {
    dir = resolve(repo);
    // Numa subpasta, o Git usaria o repositório de cima sem avisar.
    if (git(dir, "rev-parse", "--show-prefix").toString().trim() !== "") {
      throw new Error(`${label} não é a raiz de um repositório Git.`);
    }
    if (!isCommit) {
      try {
        spec = git(dir, "show-ref", "--verify", "--hash", wanted).toString().trim();
      } catch {
        throw new Error(refused);
      }
    }
  } else if (repo.includes("://") || /^[\w.-]+@[\w.-]+:/.test(repo)) {
    dir = mkdtempSync(join(scratch, "origem-"));
    git(dir, "init", "-q", "--bare");
    let expected;
    if (!isCommit) {
      const refs = git(dir, "ls-remote", "--refs", "--", repo, wanted).toString().trim();
      expected = refs.split("\n").map((line) => line.trim().split("\t"))
        .find(([, name]) => name === wanted)?.[0];
      if (!expected) throw new Error(refused);
    }
    git(dir, "fetch", "-q", "--depth=1", "--no-tags", "--end-of-options", repo, wanted);
    spec = "FETCH_HEAD";
    if (expected && git(dir, "rev-parse", "--verify", spec).toString().trim() !== expected) {
      throw new Error(`A tag mudou durante a leitura de ${label}.`);
    }
  } else {
    throw new Error(`Origem não encontrada: ${label}`);
  }
  let commit;
  try {
    commit = git(dir, "rev-parse", "--verify", "--end-of-options", `${spec}^{commit}`).toString().trim();
  } catch {
    throw new Error(refused);
  }
  if (isCommit && commit !== wanted) throw new Error(refused);
  return { dir, commit };
}

/** Arquivos versionados abaixo de `prefix`, com o caminho sem ele. */
function files({ dir, commit }, prefix) {
  const listing = git(dir, "ls-tree", "-r", "-z", "--full-tree", commit);
  const start = Buffer.from(prefix);
  const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  const found = new Map();
  for (let from = 0, end; (end = listing.indexOf(0, from)) !== -1; from = end + 1) {
    const entry = listing.subarray(from, end);
    const tab = entry.indexOf("\t");
    const [mode, type, sha] = entry.subarray(0, tab).toString("latin1").split(" ");
    const name = entry.subarray(tab + 1);
    if (!name.subarray(0, start.length).equals(start)) continue;
    // Dois nomes que viram o mesmo texto esconderiam um arquivo: nesse caso nada se conclui.
    let path;
    try {
      path = utf8.decode(name.subarray(start.length));
    } catch {
      throw new Error(`O commit ${commit} tem um nome de arquivo que não é UTF-8.`);
    }
    if (found.has(path)) throw new Error(`O commit ${commit} lista o mesmo caminho duas vezes: ${safe(path)}`);
    found.set(path, { mode, type, sha });
  }
  return found;
}

/** O que distingue duas versões diferentes do mesmo caminho. */
function describe(app, appEntry, copy, copyEntry) {
  if (appEntry.type !== copyEntry.type || (appEntry.mode === "120000") !== (copyEntry.mode === "120000")) {
    return { note: "type" };
  }
  const modes = appEntry.mode === copyEntry.mode ? {} : { modes: { app: appEntry.mode, copy: copyEntry.mode } };
  if (appEntry.sha === copyEntry.sha) return { note: "mode", ...modes };
  if (appEntry.type !== "blob") return modes;
  const one = git(app.dir, "cat-file", "blob", appEntry.sha);
  const other = git(copy.dir, "cat-file", "blob", copyEntry.sha);
  if (one.includes(0) || other.includes(0)) return { note: "binary", ...modes };
  const unix = (buffer) => buffer.toString("latin1").replaceAll("\r\n", "\n");
  return unix(one) === unix(other) ? { note: "line-endings", ...modes } : modes;
}

function compare(app, copy, prefix) {
  const mine = files(app, "");
  const theirs = files(copy, prefix);
  // Uma origem vazia viraria "tudo falta" ou "nada difere": é erro de entrada.
  if (mine.size === 0) throw new Error("O commit do app não tem arquivos.");
  if (theirs.size === 0) throw new Error(`Nenhum arquivo em ${prefix} no commit da cópia.`);
  const differences = [];
  let equal = 0;
  for (const path of [...new Set([...mine.keys(), ...theirs.keys()])].sort()) {
    const a = mine.get(path);
    const b = theirs.get(path);
    if (!b) differences.push({ path, kind: "missing-in-copy" });
    else if (!a) differences.push({ path, kind: "only-in-copy" });
    else if (a.sha === b.sha && a.mode === b.mode && a.type === b.type) equal += 1;
    else differences.push({ path, kind: "changed", ...describe(app, a, copy, b) });
  }
  return { equal, differences };
}

/** Diferenças deliberadas: `[{ "path": "arquivo ou pasta/", "reason": "por quê" }]`. */
function justifications(file) {
  if (!file) return [];
  const rules = JSON.parse(readFileSync(file, "utf8"));
  const text = (value) => typeof value === "string" && value.trim() !== "";
  if (!Array.isArray(rules) || !rules.every((rule) => text(rule?.path) && text(rule?.reason))) {
    throw new Error(`${file}: cada item precisa de "path" e de "reason" preenchidos.`);
  }
  const seen = new Set();
  for (const { path } of rules) {
    if (seen.has(path)) throw new Error(`Justificativa repetida: ${safe(path)}.`);
    seen.add(path);
  }
  return rules.map(({ path, reason }) => ({ path, reason }));
}

function separate({ equal, differences }, rules) {
  const used = new Set();
  const open = [];
  const justified = [];
  for (const difference of differences) {
    const rule = rules.find(({ path }) =>
      path.endsWith("/") ? difference.path.startsWith(path) : difference.path === path
    );
    if (!rule) {
      open.push(difference);
      continue;
    }
    used.add(rule);
    justified.push({ ...difference, reason: rule.reason });
  }
  return { equal, differences: open, justified, unusedJustifications: rules.filter((rule) => !used.has(rule)) };
}

/** Um nome vindo de fora não pode quebrar o relatório nem esconder o resto dele. */
function safe(value) {
  const code = (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, "0")}`;
  return value.replace(/[\x00-\x1f\x7f`|<\u2028\u2029]/g, code);
}

function markdown(report) {
  const origin = (name, { repo, ref, commit }) => `| ${name} | ${safe(repo)} | \`${safe(ref)}\` | \`${commit}\` |`;
  const line = ({ path, kind, note, modes, reason }) => {
    const kindLabel = reason ? ` (${KINDS[kind]})` : "";
    const details = [note && NOTES[note], modes && `${modes.app} → ${modes.copy}`, reason && safe(reason)].filter(Boolean);
    return `- \`${safe(path)}\`${kindLabel}${details.length ? ` — ${details.join("; ")}` : ""}`;
  };
  const section = (title, lines) => [`## ${title} (${lines.length})`, "", ...(lines.length ? lines : ["Nenhum."]), ""];
  return [
    `# Comparação da cópia \`${safe(report.copy.prefix)}\` com o app`,
    "",
    "| | Origem | Referência | Commit |",
    "|---|---|---|---|",
    origin("Cópia", report.copy),
    origin("App", report.app),
    "",
    `Arquivos iguais: ${report.equal}. Diferenças sem justificativa: ${report.differences.length}. ` +
      `Justificadas: ${report.justified.length}.`,
    "",
    ...Object.entries(KINDS).flatMap(([kind, title]) =>
      section(title, report.differences.filter((item) => item.kind === kind).map(line))
    ),
    ...section(
      "Diferenças justificadas",
      report.justified.map(line)
    ),
    ...section(
      "Justificativas sem efeito",
      report.unusedJustifications.map(({ path, reason }) => `- \`${safe(path)}\` — ${safe(reason)}`)
    )
  ].join("\n");
}

const reportFiles = (out) => ({ json: join(out, "comparacao.json"), md: join(out, "comparacao.md") });
const remove = (reports) => Object.values(reports).forEach((file) => rmSync(file, { force: true }));

/** Os valores de uma opção, mesmo que o resto da linha de comando esteja errado. */
function given(args, name) {
  return args
    .map((arg, index) => {
      if (arg.startsWith(`--${name}=`)) return arg.slice(name.length + 3);
      return arg === `--${name}` ? args[index + 1] : undefined;
    })
    .filter((value) => value && !value.startsWith("--"));
}

/**
 * Antes de qualquer conferência: um relatório antigo não pode passar por resultado desta
 * execução. Nunca apaga o arquivo de justificativas.
 */
function removeOlderReports(args) {
  const same = (file) => (process.platform === "win32" ? resolve(file).toLowerCase() : resolve(file));
  const kept = given(args, "allow").map(same);
  for (const out of given(args, "out")) {
    const reports = reportFiles(out);
    if (Object.values(reports).some((file) => kept.includes(same(file)))) {
      throw new Error("O arquivo de --allow não pode ter o lugar de um relatório em --out.");
    }
    remove(reports);
  }
}

function main(args) {
  removeOlderReports(args);
  const { values } = parseArgs({
    args,
    options: {
      "copy-repo": { type: "string" },
      "copy-ref": { type: "string" },
      "app-repo": { type: "string" },
      "app-ref": { type: "string" },
      prefix: { type: "string", default: "windows-app/" },
      allow: { type: "string" },
      out: { type: "string" },
      strict: { type: "boolean", default: false }
    }
  });
  const missing = ["copy-repo", "copy-ref", "app-repo", "app-ref", "out", "prefix"].filter((name) => !values[name]);
  if (missing.length) throw new Error(`Falta --${missing.join(", --")}.\n${USAGE}`);

  const reports = reportFiles(values.out);
  mkdirSync(values.out, { recursive: true });

  const prefix = `${values.prefix.replaceAll("\\", "/").replace(/\/+$/, "")}/`;
  const scratch = mkdtempSync(join(tmpdir(), "keep-comparar-"));
  try {
    const rules = justifications(values.allow);
    const app = open(values["app-repo"], values["app-ref"], scratch);
    const copy = open(values["copy-repo"], values["copy-ref"], scratch);
    const report = {
      copy: { repo: shownOrigin(values["copy-repo"]), ref: values["copy-ref"], commit: copy.commit, prefix },
      app: { repo: shownOrigin(values["app-repo"]), ref: values["app-ref"], commit: app.commit },
      ...separate(compare(app, copy, prefix), rules)
    };
    try {
      writeFileSync(reports.json, `${JSON.stringify(report, null, 2)}\n`);
      writeFileSync(reports.md, markdown(report));
    } catch (error) {
      remove(reports);
      throw error;
    }
    console.log(
      `Iguais: ${report.equal}. Diferenças sem justificativa: ${report.differences.length}. ` +
        `Justificadas: ${report.justified.length}. Relatório: ${reports.md}`
    );
    return values.strict && report.differences.length ? 1 : 0;
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

try {
  process.exitCode = main(process.argv.slice(2));
} catch (error) {
  console.error(error.message);
  process.exitCode = 2;
}
