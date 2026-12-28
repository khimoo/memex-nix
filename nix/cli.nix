{ pkgs
, vaultDir ? null
, rcloneRemote ? "gdrive"
, annexRemote ? "gdrive"
, folder ? "memex-annex"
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
  runtimeInputs = [ pkgs.coreutils pkgs.git pkgs.git-annex pkgs.openssh pkgs.diffutils ];
  text = ''
    vault=${if vaultDir == null then ''"$HOME/memex"'' else lib.escapeShellArg vaultDir}
    remote=${lib.escapeShellArg annexRemote}
    seed_args=(${lib.escapeShellArgs (
      lib.optional obsidian "--obsidian"
      ++ lib.optionals (skeletonLinkSource != null) [ "--link-source" skeletonLinkSource ]
    )})
    setup=
    sync=
    ${lib.optionalString syncEnabled ''
      setup=${lib.getExe setup}
      sync=${lib.getExe sync}
    ''}
    init=${lib.getExe init}
    seed=${lib.getExe seed}
    ${builtins.readFile ./cli.sh}
  '';
}
