{
  description = "memex の home-manager モジュール。Obsidian、vault の骨格、ホワイトリスト式 Drive 同期と、読書環境のツール(packages/)を提供する";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.11";
    # 単独でもビルドできる flake。それぞれが検証済みの nixpkgs を固定しているので follows しない。
    book-map.url = "path:./packages/book-map";
    library-sync.url = "path:./packages/library-sync";
    quaderno-sync.url = "path:./packages/quaderno-sync";
  };

  outputs = { self, nixpkgs, book-map, library-sync, quaderno-sync }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = nixpkgs.lib.genAttrs systems;

      skeletonFor = system: import ./nix/skeleton.nix {
        pkgs = nixpkgs.legacyPackages.${system};
      };
      seedVaultFor = system: import ./nix/seed-vault.nix {
        pkgs = nixpkgs.legacyPackages.${system};
        skeleton = skeletonFor system;
      };
      initVaultFor = system: import ./nix/init-vault.nix {
        pkgs = nixpkgs.legacyPackages.${system};
      };

      # obsidian は unfree。利用者に NIXPKGS_ALLOW_UNFREE を
      # 要求しないよう、この flake の側で許可した pkgs を用意する。
      obsidianFor = system: import ./nix/obsidian.nix {
        pkgs = import nixpkgs {
          inherit system;
          config.allowUnfree = true;
        };
      };
    in
    {
      homeModules.memex = import ./nix/hm-module.nix;
      homeModules.default = self.homeModules.memex;
      homeModules.library-sync = library-sync.homeModules.default;
      homeModules.quaderno-sync = quaderno-sync.homeModules.default;
      homeModules.reading-desk = import ./nix/reading-desk.nix {
        librarySync = library-sync;
        quadernoSync = quaderno-sync;
      };
      homeModules.reading-in-memex = import ./nix/reading-in-memex.nix;

      packages = forAllSystems (system: {
        default = self.packages.${system}.memex;
        memex = import ./nix/cli.nix { pkgs = nixpkgs.legacyPackages.${system}; };
        seed-vault = seedVaultFor system;
        init-vault = initVaultFor system;
        vault-skeleton = skeletonFor system;
        obsidian = obsidianFor system;
      } // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") {
        book-map = book-map.packages.${system}.default;
        library-sync = library-sync.packages.${system}.default;
        quaderno-sync = quaderno-sync.packages.${system}.default;
        inherit (quaderno-sync.packages.${system}) merge-ink;
      });

      devShells.x86_64-linux.book-map = book-map.devShells.x86_64-linux.default;

      checks = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          tools = pkgs.symlinkJoin {
            name = "vault-layout-test-tools";
            paths = [ (seedVaultFor system) (initVaultFor system) ];
          };
        in {
          sync = pkgs.runCommand "memex-sync-tests" {
            nativeBuildInputs = [ pkgs.python3 pkgs.bash pkgs.rclone pkgs.coreutils pkgs.gnugrep
              pkgs.gnused pkgs.git pkgs.git-annex pkgs.file ];
            MEMEX_GITATTRIBUTES = ./skeleton/.gitattributes;
            MEMEX_SYNC_TEMPLATE = pkgs.writeText "memex-sync-template.sh" (import ./nix/sync-script.nix {
              pkgs = pkgs // { writeShellApplication = value: value; };
              rcloneRemote = "test";
              vaultDir = "@VAULT@";
              annexRemote = "drive";
            }).text;
          } ''
            export HOME=$TMPDIR
            python3 ${./tests/test_sync.py} -v
            touch $out
          '';
          module = assert import ./tests/module.nix { inherit pkgs; };
            pkgs.runCommand "memex-module-tests" { } "touch $out";
          layout = pkgs.runCommand "vault-layout-tests" {
            nativeBuildInputs = [ pkgs.python3 pkgs.git ];
          } ''
            export LAYOUT_ROOT=${self}
            export VAULT_TOOLS=${tools}/bin
            python3 ${./tests/test_layout.py} -v
            touch $out
          '';
          book-map-links = pkgs.runCommand "book-map-links-tests" {
            nativeBuildInputs = [ pkgs.nodejs ];
          } ''
            export LAYOUT_ROOT=${self}
            node --test ${./tests/test_book_map_links.js}
            touch $out
          '';
        } // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") {
          # cargo test はパッケージのビルドの中で走る。
          book-map = book-map.packages.${system}.default;
          library-sync = library-sync.checks.${system}.sync;
          quaderno-sync = quaderno-sync.checks.${system}.sync;
          reading =
            let
              config = import ./tests/reading.nix {
                inherit pkgs;
                modules = with self.homeModules; [ memex reading-desk reading-in-memex ];
              };
              names = set: builtins.attrNames set;
            in
            assert builtins.all (entry: entry.assertion) config.assertions;
            assert names config.systemd.user.services == [ "library-backup" "library-sync" ];
            assert names config.systemd.user.timers == [ "library-backup" "library-sync" ];
            assert config.services.quaderno-sync.linkRoots
              == map (dir: "/home/test/vault/${dir}") [ "Library" "Desks" "attachments" ];
            pkgs.runCommand "reading-in-memex-tests" {
              nativeBuildInputs = [ pkgs.python3 pkgs.git ];
              READING_SERVICES = pkgs.writeText "services.json" (builtins.toJSON config.systemd.user.services);
            } ''
              export HOME=$TMPDIR LC_ALL=C.UTF-8
              cp ${./tests/test_reading.py} test_reading.py
              for name in test_scope_move_and_restore test_broken_setup_stops_without_changes; do
                python3 -B -m unittest -v "test_reading.Vaults.$name" & pids+=($!)
              done
              for pid in "''${pids[@]}"; do wait "$pid"; done
              touch $out
            '';
        });

      formatter = forAllSystems (system: nixpkgs.legacyPackages.${system}.nixpkgs-fmt);
    };
}
