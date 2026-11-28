// Pegamento mínimo: lanza `quetz lsp` y pinta los rangos que manda en `quetz/decorations`.
// Toda la lógica (qué es una parte, qué color se lee en cada tema) vive en Rust.
const vscode = require('vscode');
const { LanguageClient } = require('vscode-languageclient/node');

let client;
/** Tipos de decoración ya creados, por clase y color: VS Code no permite cambiarles el estilo. */
const types = new Map();
/** Últimos grupos que mandó el servidor para cada documento. */
const groupsByUri = new Map();

function decorationType(kind, dark, light) {
  const key = `${kind}|${dark}|${light}`;
  if (!types.has(key)) {
    const style = (color) =>
      kind === 'name'
        ? { color, fontWeight: 'bold' }
        : { borderColor: color, borderStyle: 'solid', borderWidth: '0 0 0 3px' };
    types.set(
      key,
      vscode.window.createTextEditorDecorationType({
        isWholeLine: kind === 'part',
        dark: style(dark),
        light: style(light),
      }),
    );
  }
  return key;
}

function paint(editor) {
  const groups = groupsByUri.get(editor.document.uri.toString());
  if (!groups) return;
  const toRange = (r) => client.protocol2CodeConverter.asRange(r);
  const wanted = new Map();
  for (const g of groups) {
    wanted.set(decorationType('name', g.dark, g.light), g.names.map(toRange));
    wanted.set(decorationType('part', g.dark, g.light), g.parts.map(toRange));
  }
  // Los tipos que ya no se usan se vacían; si no, quedarían pintados los rangos viejos.
  for (const [key, type] of types) editor.setDecorations(type, wanted.get(key) ?? []);
}

async function activate(context) {
  const command = vscode.workspace.getConfiguration('quetz').get('path') || 'quetz';
  client = new LanguageClient(
    'quetz',
    'Quetz',
    { command, args: ['lsp'] },
    {
      documentSelector: [
        { language: 'quetz' },
        { scheme: 'file', pattern: '**/quetz.toml' },
      ],
    },
  );
  client.onNotification('quetz/decorations', ({ uri, groups }) => {
    groupsByUri.set(uri, groups);
    for (const e of vscode.window.visibleTextEditors) {
      if (e.document.uri.toString() === uri) paint(e);
    }
  });
  context.subscriptions.push(
    vscode.window.onDidChangeVisibleTextEditors((editors) => editors.forEach(paint)),
    vscode.workspace.onDidCloseTextDocument((d) => groupsByUri.delete(d.uri.toString())),
    { dispose: () => types.forEach((t) => t.dispose()) },
  );
  try {
    await client.start();
  } catch (e) {
    vscode.window.showErrorMessage(
      `Quetz: no pude iniciar \`${command} lsp\`. Instala la CLI (cargo install --path crates/quetz-cli) o ajusta quetz.path. ${e.message ?? e}`,
    );
  }
}

function deactivate() {
  return client?.stop();
}

module.exports = { activate, deactivate };
