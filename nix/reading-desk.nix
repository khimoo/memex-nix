# 本棚(Library)・机(Desks)・QUADERNO を root の下にまとめ、library-sync と quaderno-sync をつなぐ。
{ librarySync, quadernoSync }:
{ config, lib, pkgs, ... }:
let
  cfg = config.services.reading-desk;
  inherit (pkgs.stdenv.hostPlatform) system;
in
{
  imports = [ librarySync.homeModules.default quadernoSync.homeModules.default ];

  options.services.reading-desk = {
    enable = lib.mkEnableOption "本棚・机・QUADERNO をまとめた読書環境";
    root = lib.mkOption {
      type = lib.types.strMatching "/.+";
      default = "${config.home.homeDirectory}/Reading";
      defaultText = "~/Reading";
      description = "Library/、Desks/、QUADERNO/ を置く親ディレクトリの絶対パス。";
    };
  };

  config = lib.mkIf cfg.enable {
    home.sessionVariables.BOOK_MAP_ROOT = cfg.root;
    services.library-sync = {
      enable = true;
      directory = lib.mkDefault "${cfg.root}/Library";
      inkMerger = lib.getExe quadernoSync.packages.${system}.merge-ink;
    };
    services.quaderno-sync = {
      enable = true;
      directory = lib.mkDefault "${cfg.root}/QUADERNO";
    };
  };
}
