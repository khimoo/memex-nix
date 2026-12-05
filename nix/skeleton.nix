{ pkgs }:

pkgs.runCommandLocal "vault-skeleton" { } ''
  cp -r ${../skeleton} $out
''
