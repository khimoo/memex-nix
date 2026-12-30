{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/1fbe61b5b2777efca71359c92e61e1a638760997";
  outputs = { nixpkgs, ... }:
    let pkgs = nixpkgs.legacyPackages.x86_64-linux;
        book-map = pkgs.callPackage ./package.nix {};
    in {
      packages.x86_64-linux.default = book-map;
      devShells.x86_64-linux.default = pkgs.mkShell {
        inputsFrom = [ book-map ];
        packages = [ pkgs.rustfmt ];
        shellHook = ''
          export XDG_DATA_DIRS="$GSETTINGS_SCHEMAS_PATH:$XDG_DATA_DIRS"
        '';
      };
    };
}
