{ pkgs
, vaultDir ? null
, rcloneRemote ? "gdrive"
, annexRemote ? "gdrive"
, folder ? "memex-annex"
, excludePaths ? [ ]
, syncEnabled ? true
, obsidian ? true
, skeletonLinkSource ? null
}:
let
  inherit (pkgs) lib;
  init = import ./init-vault.nix { inherit pkgs; };
  seed = import ./seed-vault.nix {
    inherit pkgs;
    skeleton = import ./skeleton.nix { inherit pkgs; };
  };
  setup = import ./setup.nix { inherit pkgs vaultDir rcloneRemote annexRemote folder; };
  sync = import ./sync-script.nix { inherit pkgs vaultDir rcloneRemote annexRemote; };
in
pkgs.writeShellApplication {
  name = "memex";
  runtimeInputs = [ pkgs.coreutils pkgs.git pkgs.openssh pkgs.rsync pkgs.findutils ] ++ lib.optional syncEnabled pkgs.git-annex;
  text = ''
    vault=${if vaultDir == null then ''"$HOME/memex"'' else lib.escapeShellArg vaultDir}
    remote=${lib.escapeShellArg annexRemote}
    seed_args=(${lib.escapeShellArgs (
      lib.optional obsidian "--obsidian"
      ++ lib.optionals (skeletonLinkSource != null) [ "--link-source" skeletonLinkSource ]
    )})
    excludes=(${lib.escapeShellArgs (map (name: "--exclude=/${name}/") excludePaths)})
    exclude=${if excludePaths == [ ] then ":" else lib.getExe (import ./exclude.nix { inherit pkgs excludePaths; })}
    setup=
    sync=
    ${lib.optionalString syncEnabled ''
      excludes=(${lib.escapeShellArgs (map (name: "--exclude=/${name}/") excludePaths)})
    exclude=${if excludePaths == [ ] then ":" else lib.getExe (import ./exclude.nix { inherit pkgs excludePaths; })}
    setup=${lib.getExe setup}
      sync=${lib.getExe sync}
    ''}
    init=${lib.getExe init}
    seed=${lib.getExe seed}
    ${builtins.readFile ./cli.sh}
  '';
}
