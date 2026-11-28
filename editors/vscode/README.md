# Quetz para VS Code

Soporte de editor para [Quetz](https://github.com/RemiH06/Quetz), el lenguaje de programación musical.

- Resaltado de `.qtz`: notas, silencios, números con unidad, decoradores y palabras clave.
- Cada `@instrumento` se pinta con el color que le da `quetz.toml`, y una barra de 3 px de ese color marca todas las líneas de la parte que decora. El color se aclara u oscurece (sin cambiar el matiz) hasta leerse con contraste AA en temas claros y oscuros.
- Errores de `quetz check` mientras escribes, también en los módulos importados y en el manifiesto.
- Muestra y selector de color en cada `color = "#RRGGBB"` de `quetz.toml`.

## Requisitos

La extensión usa el servidor `quetz lsp`, que viene en la CLI. Instálala desde la raíz del repositorio:

```bash
cargo install --path crates/quetz-cli
```

Si `quetz` no está en el `PATH`, apunta el ajuste `quetz.path` al ejecutable.

## Empaquetar

```bash
cd editors/vscode
npm install --omit=dev
npx @vscode/vsce package
code --install-extension quetz-0.1.0.vsix
```
