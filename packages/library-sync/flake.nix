{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/1fbe61b5b2777efca71359c92e61e1a638760997";
  outputs = { nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      python = pkgs.python3.withPackages (p: [ p.pymupdf ]);
      src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [ ./backup.py ./cli.py ./history.py ./recovery.py ./sharing.py ./storage.py ./selection.py ];
      };
      package = pkgs.writeShellScriptBin "library-sync" ''
        export PATH=${pkgs.lib.makeBinPath [ pkgs.restic pkgs.rclone ]}:"$PATH"
        exec ${python}/bin/python3 -B ${src}/cli.py "$@"
      '';
    in {
      packages.${system}.default = package;
      homeModules.default = import ./home.nix package;
      checks.${system}.sync = pkgs.runCommand "library-sync-tests" {
        nativeBuildInputs = [ pkgs.restic ];
      } ''
        export HOME=$TMPDIR
        cp ${src}/*.py .
        cp ${./test_sync.py} test_sync.py
        # Each restic call derives a key, so run the independent tests side by side.
        grep -o 'def test_[a-z_]*' test_sync.py | cut -d' ' -f2 |
          xargs -P "$NIX_BUILD_CORES" -I{} ${python}/bin/python3 -B -m unittest -v test_sync.TwoPCs.{}
        touch $out
      '';
    };
}
