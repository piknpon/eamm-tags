# `eamm-tags.yazi`

Plugin oficial de Yazi para **`eamm-tags`** (Familia Eamm Shell).

## Integración en Home Manager (`/etc/nixos/home/eamm/programs/yazi/`)

1. En `plugins.nix`:
   ```nix
   programs.yazi.plugins = {
     eamm-tags = eamm-tags.yaziPlugin;
   };
   ```
2. En `init.lua`:
   ```lua
   require("eamm-tags"):setup {
     bin = "eamm-tags",
     max_tags = 3,
     show_status = true,
     sync_rename = true,
   }
   ```
3. En `keymap.nix` (sin colisiones con `t` ni `f`, usando el prefijo libre `#` y `m t`):
   ```nix
   { on = [ "#" "t" ]; run = "plugin eamm-tags tag";     desc = "Etiquetar archivos (eamm-tags)"; }
   { on = [ "#" "f" ]; run = "plugin eamm-tags search";  desc = "Buscar por tags con fzf (eamm-tags)"; }
   { on = [ "#" "q" ]; run = "plugin eamm-tags query";   desc = "Consulta booleana (eamm-tags)"; }
   { on = [ "#" "g" ]; run = "plugin eamm-tags grid";    desc = "Abrir vista grid (eamm-vium-vium)"; }
   { on = [ "#" "i" ]; run = "plugin eamm-tags index";   desc = "Indexar carpeta actual (eamm-tags)"; }
   { on = [ "#" "r" ]; run = "plugin eamm-tags refresh"; desc = "Refrescar caché de tags"; }
   { on = [ "m" "t" ]; run = "linemode tags";            desc = "Linemode: tags (eamm-tags)"; }
   ```
