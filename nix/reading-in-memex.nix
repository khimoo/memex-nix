# 読書環境を memex の Vault に置く。homeModules の memex と reading-desk を一緒に import して使う。
{ config, lib, pkgs, ... }:
let
  memex = config.services.memex;
  folders = [ "Library" "Desks" "attachments" ];
  guard = {
    Unit.ConditionPathIsDirectory = "${memex.vaultDir}/.git";
    Service.ExecStartPre = "${lib.getExe memex.package} apply-excludes";
  };
in
{
  options.services.reading-desk.inMemex = lib.mkEnableOption ''
    memex の Vault を読書環境の置き場にし、Library/、Desks/、attachments/ を一つの library-sync でまとめて扱う。
    services.library-sync.repository には、この3つのフォルダ専用の新しい保存先を指定する'';

  config = lib.mkIf (config.services.reading-desk.enable && config.services.reading-desk.inMemex) {
    services.reading-desk.root = memex.vaultDir;
    services.quaderno-sync.linkRoots = map (dir: "${memex.vaultDir}/${dir}") folders;
    services.library-sync = {
      directory = memex.vaultDir;
      inherit folders;
      include = [ "Library/**" "attachments/**" ] ++ map (ext: "Desks/**/*.${ext}") [
        "pdf" "png" "jpg" "jpeg" "webp" "gif" "svg" "mp4" "csv"
      ];
      exclude = map (dir: "Desks/**/${dir}/**") [
        "target" "node_modules" "dist" "build" "__pycache__" "venv" "result"
      ];
      fileFilter = lib.getExe (pkgs.writeShellApplication {
        name = "desk-files";
        runtimeInputs = [ pkgs.gitMinimal pkgs.python3 ];
        text = "exec python3 -I ${./desk_files.py}";
      });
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
      "library-sync" "library-backup"
    ] (_: guard);
  };
}
