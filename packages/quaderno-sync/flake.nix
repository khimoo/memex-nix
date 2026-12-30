{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/1fbe61b5b2777efca71359c92e61e1a638760997";
  outputs = { nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      driver = pkgs.callPackage ./quaderno.nix {};
      python = pkgs.python3.withPackages (p: [ p.pymupdf driver ]);
      src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [ ./cli.py ./exchange.py ./device.py ./pan.py ./inkmerge.py ./inkstate.py ];
      };
      tests = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [ ./test_sync.py ./test_inkstate.py ];
      };
      package = pkgs.writeShellScriptBin "quaderno-sync" ''
        export PATH=${pkgs.lib.makeBinPath [ pkgs.bluez pkgs.networkmanager ]}:"$PATH"
        exec ${python}/bin/python3 -B ${src}/cli.py "$@"
      '';
    in {
      packages.${system} = {
        default = package;
        merge-ink = pkgs.writeShellScriptBin "merge-ink" ''
          export PYTHONPATH=${src}
          exec ${pkgs.python3.withPackages (p: [ p.pymupdf ])}/bin/python3 -B ${./merge_ink.py} "$@"
        '';
      };
      homeModules.default = import ./home.nix package;
      checks.${system}.sync = pkgs.runCommand "quaderno-sync-tests" {} ''
        PYTHONPATH=${src}:${tests} ${python}/bin/python3 -B -m unittest test_sync test_inkstate
        touch $out
      '';
    };
}
