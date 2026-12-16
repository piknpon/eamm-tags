# eamm-tags

Indexador multimedia jerárquico rápido, ligero y desacoplado para la **Familia Eamm Shell**, construido en **Rust + SQLite (WAL) + BLAKE3** con integración nativa para **Yazi** y **`eamm-vium-vium`**, diseñado **NixOS/Flake-first**.

## Arquitectura

- **Core CLI (`eamm-tags`):** escaneo paralelo (`ignore` + `rayon`), huella digital parcial `BLAKE3` (`size_bytes LE + primeros 64 KiB + últimos 64 KiB`), almacenamiento SQLite (`WAL`, `STRICT`, `WITHOUT ROWID`, *Materialized Paths*), conciliación de archivos movidos por `(dev_id, inode)` y `(blake3_partial, size_bytes)`, y parser booleano (`AND`, `OR`, `NOT`, paréntesis, `=tag` exacto, `type:`, `path:`, `untagged`).
- **Yazi (`integrations/yazi/eamm-tags.yazi`):** etiquetado por lotes (`# t`), búsqueda interactiva con `fzf` (`# f`), consulta booleana libre (`# q`), vista grid (`# g`), indexado rápido (`# i`), `Linemode:tags` (`m t`) + barra de estado con 1 sola consulta TSV por carpeta, y sincronización en vivo vía `DDS` (`rename` / `move`).
- **`eamm-vium-vium`:** consume `eamm-tags q --json | eamm-vium-vium --stdin --pick` para explorar resultados en cuadrícula con badges de tags y devolver la ruta elegida a Yazi (`reveal`).

## Comandos principales

```bash
# Indexar directorios (omite archivos sin cambios por size + mtime)
eamm-tags index ~/Pictures ~/Videos
eamm-tags index --prune 30 ~/Pictures

# Etiquetar en lote (+tag / -tag; indexa al vuelo si no existía)
eamm-tags tag +arte/3d +render -wip -- foto1.png foto2.png

# Consultas booleanas y jerárquicas
eamm-tags q "(viajes/peru OR viajes/bolivia) AND nocturna AND NOT borrador"
eamm-tags q "viajes" --json
eamm-tags q "=viajes"               # coincidencia exacta (sin subtags)
eamm-tags q "type:image untagged"   # filtro por tipo y sin etiquetas

# Listar tags, carpeta actual (Yazi Linemode) y mantenimiento
eamm-tags tags --flat
eamm-tags list-dir ~/Pictures --json
eamm-tags mv /ruta/vieja /ruta/nueva
eamm-tags tag-rename viajes trips --recursive
eamm-tags tag-rm borrador
eamm-tags status
```

## Flujos combinados

```bash
# Abrir resultados en cuadrícula con badges de tags
eamm-tags q "arte AND NOT wip" --json | eamm-vium-vium --stdin

# Modo selector (imprime la ruta elegida al pulsar Enter)
eamm-tags q "viajes/peru" --json | eamm-vium-vium --stdin --pick
```

## Uso en NixOS / Home Manager (`/etc/nixos/flake.nix`)

```nix
inputs = {
  eamm-tags = {
    url = "path:/home/eamm/Projects/eamm-tags"; # o github:piknpon/eamm-tags
    inputs.nixpkgs.follows = "nixpkgs";
  };
};
```

En Home Manager:

```nix
imports = [ eamm-tags.homeManagerModules.default ];

programs.eamm-tags = {
  enable = true;
  settings = {
    roots = [ "/home/eamm/Pictures" "/home/eamm/Videos" ];
    prune_days = 30;
  };
  autoIndex = {
    enable = false;
    interval = "30m";
  };
};
```

## Desarrollo local

```bash
nix develop
cargo test
cargo clippy --all-targets -- -D warnings
nix build
./result/bin/eamm-tags --help
```
