{
  lib,
  rustPlatform,
  pkg-config,
  sqlite,
}:

rustPlatform.buildRustPackage {
  pname = "eamm-tags";
  version = "0.1.0";

  nativeBuildInputs = [ pkg-config ];
  buildInputs = [ sqlite ];

  src = lib.cleanSourceWith {
    src = ../.;
    filter =
      path: _type:
      let
        base = baseNameOf path;
      in
      !(lib.elem base [
        "target"
        "result"
        ".git"
        ".direnv"
      ]);
  };

  cargoLock = {
    lockFile = ../Cargo.lock;
  };

  meta = with lib; {
    description = "Fast, lightweight hierarchical multimedia tagger for Familia Eamm Shell";
    license = with licenses; [
      mit
      asl20
    ];
    platforms = platforms.linux;
    mainProgram = "eamm-tags";
  };
}
