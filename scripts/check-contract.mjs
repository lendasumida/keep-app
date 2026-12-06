// Confere que o contrato (contracts/v1) e o design/PROTOCOL.md do app e do servidor são
// iguais, sem contar o fim de linha. Nenhum dos testes compara um repositório com o outro.
// Uso: node scripts/check-contract.mjs <pasta do servidor>
// Sai com 0 se forem iguais, 1 se diferirem e 2 se não der para comparar.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const CONTRACT = "contracts/v1";
const DOCUMENT = "design/PROTOCOL.md";

function names(root) {
  const folder = join(root, CONTRACT);
  return existsSync(folder) ? readdirSync(folder).map((name) => `${CONTRACT}/${name}`) : [];
}

function content(root, name) {
  const file = join(root, name);
  return existsSync(file) ? readFileSync(file, "latin1").replaceAll("\r\n", "\n") : null;
}

/** Uma linha por arquivo que não bate; nenhuma quando os dois são iguais. */
export function compareContracts(app, peek) {
  const all = new Set([...names(app), ...names(peek), DOCUMENT]);
  const problems = [];
  for (const name of [...all].sort()) {
    const mine = content(app, name);
    const theirs = content(peek, name);
    if (mine === null && theirs === null) problems.push(`${name}: falta nos dois`);
    else if (mine === null) problems.push(`${name}: falta no app`);
    else if (theirs === null) problems.push(`${name}: falta no servidor`);
    else if (mine !== theirs) problems.push(`${name}: conteúdo diferente`);
  }
  return problems;
}

function main(args) {
  const [peek] = args;
  if (args.length !== 1 || !existsSync(peek) || !statSync(peek).isDirectory()) {
    console.error("Uso: node scripts/check-contract.mjs <pasta do servidor>");
    return 2;
  }
  const app = fileURLToPath(new URL("..", import.meta.url));
  const problems = compareContracts(app, peek);
  if (problems.length) {
    console.error(`O contrato do app e o do servidor diferem:\n${problems.join("\n")}`);
    return 1;
  }
  console.log("Contrato e protocolo iguais nos dois.");
  return 0;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2));
}
