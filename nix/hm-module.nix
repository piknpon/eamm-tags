self:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.eamm-tags;
  tomlFormat = pkgs.formats.toml { };
in
{
  options.programs.eamm-tags = {
    enable = lib.mkEnableOption "eamm-tags hierarchical multimedia tagger";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      description = "The eamm-tags package to install.";
    };

    settings = lib.mkOption {
      type = tomlFormat.type;
      default = { };
      example = lib.literalExpression ''
        {
          roots = [
            "/home/user/Pictures"
            "/home/user/Videos"
          ];
          prune_days = 30;
          respect_gitignore = false;
          include_hidden = false;
        }
      '';
      description = "Configuration written to ~/.config/eamm-tags/config.toml.";
    };

    autoIndex = {
      enable = lib.mkEnableOption "periodic background indexing via systemd user timer";

      interval = lib.mkOption {
        type = lib.types.str;
        default = "30m";
        description = "Systemd OnUnitActiveSec interval between background index runs.";
      };
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];

    xdg.configFile."eamm-tags/config.toml" = lib.mkIf (cfg.settings != { }) {
      source = tomlFormat.generate "eamm-tags-config.toml" cfg.settings;
    };

    systemd.user.services.eamm-tags-index = lib.mkIf cfg.autoIndex.enable {
      Unit = {
        Description = "eamm-tags periodic multimedia index";
      };
      Service = {
        Type = "oneshot";
        ExecStart = "${lib.getExe cfg.package} index --quiet";
        Nice = 15;
        IOSchedulingClass = "idle";
      };
    };

    systemd.user.timers.eamm-tags-index = lib.mkIf cfg.autoIndex.enable {
      Unit = {
        Description = "Periodic eamm-tags multimedia indexing";
      };
      Timer = {
        OnBootSec = "5m";
        OnUnitActiveSec = cfg.autoIndex.interval;
        Persistent = true;
      };
      Install = {
        WantedBy = [ "timers.target" ];
      };
    };
  };
}
