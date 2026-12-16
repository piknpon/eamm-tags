{
  description = "eamm-tags — fast, lightweight hierarchical multimedia tagger for Familia Eamm Shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (
        pkgs:
        let
          eamm-tags = pkgs.callPackage ./nix/package.nix { };
        in
        {
          default = eamm-tags;
          inherit eamm-tags;
        }
      );

      overlays.default = final: _prev: {
        eamm-tags = final.callPackage ./nix/package.nix { };
      };

      homeManagerModules.default = import ./nix/hm-module.nix self;

      yaziPlugin = ./integrations/yazi/eamm-tags.yazi;

      devShells = forAllSystems (
        pkgs:
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              rust-analyzer
              pkg-config
              sqlite
            ];
          };
        }
      );
    };
}
