package:
{ config, lib, ... }:
let
  cfg = config.services.quaderno-sync;
  quote = value: builtins.replaceStrings [ "%" "$" ] [ "%%" "$$" ] (builtins.toJSON value);
in {
  options.services.quaderno-sync = {
    enable = lib.mkEnableOption "QUADERNO sync";
    directory = lib.mkOption {
      type = lib.types.strMatching "/.+";
      default = "${config.home.homeDirectory}/QUADERNO";
    };
    linkRoots = lib.mkOption {
      type = lib.types.listOf (lib.types.strMatching "/.+");
      default = [];
      description = "Directories to search for original PDFs by document ID.";
    };
    autoSync = lib.mkEnableOption "periodic QUADERNO sync";
    intervalSeconds = lib.mkOption { type = lib.types.ints.positive; default = 300; };
  };
  config = lib.mkIf cfg.enable {
    home.packages = [ package ];
    home.sessionVariables.QUADERNO_DIRECTORY = lib.escape [ "\\" "\"" "$" "`" ] cfg.directory;
    home.sessionVariables.QUADERNO_LINK_ROOTS =
      lib.escape [ "\\" "\"" "$" "`" ] (builtins.toJSON cfg.linkRoots);
    systemd.user.services.quaderno-sync = lib.mkIf cfg.autoSync {
      Unit.Description = "Synchronize PDFs with QUADERNO";
      Service = {
        Type = "oneshot";
        Environment = [ (quote "QUADERNO_LINK_ROOTS=${builtins.toJSON cfg.linkRoots}") ];
        ExecStart = "${lib.getExe package} sync --directory ${quote cfg.directory} --if-online";
        UMask = "0077";
        TimeoutStartSec = "30min";
      };
    };
    systemd.user.timers.quaderno-sync = lib.mkIf cfg.autoSync {
      Timer = { OnActiveSec = "30s"; OnUnitInactiveSec = "${toString cfg.intervalSeconds}s"; };
      Install.WantedBy = [ "timers.target" ];
    };
  };
}
