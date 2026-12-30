# 読書環境を memex の Vault に置く。homeModules の memex と reading-desk を一緒に import して使う。
{ config, lib, pkgs, ... }:
let
  memex = config.services.memex;
  guard = {
    Unit.ConditionPathIsDirectory = "${memex.vaultDir}/.git";
    Service.ExecStartPre = "${lib.getExe memex.package} apply-excludes";
  };
in
{
  options.services.reading-desk.inMemex = lib.mkEnableOption ''
    memex の Vault を読書環境の置き場にし、attachments/ と Desks/ も library-sync で同期する。
    services.library-sync.collections の attachments と desks に repository の指定が要る'';

  config = lib.mkIf (config.services.reading-desk.enable && config.services.reading-desk.inMemex) {
    services.reading-desk.root = memex.vaultDir;
    services.library-sync.collections = {
      attachments.directory = "${memex.vaultDir}/attachments";
      desks = {
        directory = "${memex.vaultDir}/Desks";
        include = map (ext: "**/*.${ext}") [
          "pdf" "png" "jpg" "jpeg" "webp" "gif" "svg" "mp4" "csv"
        ];
        exclude = map (dir: "**/${dir}/**") [
          "target" "node_modules" "dist" "build" "__pycache__" "venv" "result"
        ];
        fileFilter = lib.getExe (pkgs.writeShellApplication {
          name = "desk-files";
          runtimeInputs = [ pkgs.gitMinimal pkgs.python3 ];
          text = "exec python3 -I ${./desk_files.py}";
        });
      };
    };
    services.memex.excludePaths = [
      "attachments"
      ".attachments-sync"
      ".Desks-sync"
      "Library"
      ".Library-sync"
      "QUADERNO"
      "Reading"
      ".Reading-share"
    ];
    systemd.user.services = lib.genAttrs [
      "attachments-sync" "attachments-backup"
      "desks-sync" "desks-backup"
      "library-sync" "library-backup"
    ] (_: guard);
  };
}
