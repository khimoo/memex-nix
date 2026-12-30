# reading-in-memex を評価した config を返す。
{ pkgs, modules }:
let
  inherit (pkgs) lib;
  any = default: lib.mkOption { inherit default; type = lib.types.anything; };
in
(lib.evalModules {
  specialArgs = { inherit pkgs; };
  modules = modules ++ [{
    options = {
      assertions = lib.mkOption { type = lib.types.listOf lib.types.attrs; default = [ ]; };
      home.packages = lib.mkOption { type = lib.types.listOf lib.types.package; default = [ ]; };
      home.homeDirectory = any "/home/test";
      home.sessionVariables = lib.mkOption { type = lib.types.attrsOf lib.types.str; default = { }; };
      home.activation = any { };
      xdg.dataHome = any "/home/test/.local/share";
      systemd.user = any { };
      launchd.agents = any { };
    };
    config.services = {
      memex = { enable = true; vaultDir = "/home/test/vault"; };
      reading-desk = { enable = true; inMemex = true; };
      library-sync = {
        node = "desktop";
        repository = "rclone:test:vault";
        passwordFile = "/home/test/password";
        autoSync = true;
        dailyBackup = true;
      };
    };
  }];
}).config
