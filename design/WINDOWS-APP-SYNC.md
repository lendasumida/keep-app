# Comparar com a cópia do app em outro repositório

O Pull Request no projeto original do servidor leva uma cópia deste repositório na pasta
`windows-app/`. O comando abaixo mostra no que ela difere do app. Ele **só lê** as árvores
do Git: não faz checkout, não copia arquivos, não executa nada da origem e não altera o
Pull Request.

Precisa do Node.js 24 ou mais novo e do Git 2.45 ou mais novo (antes disso, uma pasta de
origem mal configurada poderia fazer o Git rodar um comando ao buscar um arquivo ausente).
Se o `git` não estiver no `PATH`, aponte `KEEP_GIT` para ele.

## Uso

Na raiz deste repositório:

```powershell
node scripts/compare-windows-app.mjs `
  --copy-repo https://github.com/lendasumida/peek.git `
  --copy-ref <commit do Pull Request, com 40 caracteres> `
  --app-repo . `
  --app-ref v0.3.0 `
  --out dist/comparacao
```

| Opção | O que é |
|---|---|
| `--copy-repo`, `--app-repo` | Pasta na raiz de um repositório, ou o endereço dele |
| `--copy-ref`, `--app-ref` | Commit completo ou tag. Ramos (como `main`) são recusados, porque mudam |
| `--prefix` | Pasta da cópia; o padrão é `windows-app/` |
| `--out` | Onde gravar `comparacao.md` e `comparacao.json` |
| `--allow` | Diferenças deliberadas (abaixo) |
| `--strict` | Falha se sobrar diferença sem justificativa |

Para saber o commit atual do Pull Request:
`gh pr view 2 -R JoaoCardoso00/peek --json headRefOid`.

Compare separadamente a **versão publicada** (a tag) e o **código atual** (o commit de
`git rev-parse main`): o que está na `main` não é necessariamente o que foi publicado.

## Resultado

| Código de saída | Significado |
|---|---|
| 0 | O relatório foi gerado. Com `--strict`, também não há diferença sem justificativa |
| 1 | Só com `--strict`: há diferenças sem justificativa |
| 2 | Erro de uso, de entrada ou de rede. Não há relatório, e nada se conclui |

A cada execução, os arquivos `comparacao.md` e `comparacao.json` da pasta de `--out` são
apagados antes de tudo. O arquivo de `--allow` não pode ser um deles.

Só entram arquivos versionados. Diferença só no fim de linha ou na permissão também conta.
Um commit com nome de arquivo que não é UTF-8, ou com o mesmo caminho duas vezes, é erro.

## Diferenças deliberadas

Um arquivo JSON, com o motivo de cada uma. `path` é relativo à raiz do app; terminando em
`/`, vale para a pasta inteira.

```json
[{ "path": "app/exemplo.txt", "reason": "por que a cópia não leva este arquivo" }]
```

Elas continuam no relatório, separadas, e uma justificativa sem efeito é apontada.

## Testes

```powershell
node --test scripts/compare-windows-app.test.mjs
```

O CI roda estes testes, mas não a comparação.
