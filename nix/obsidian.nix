{ pkgs, syncEnabled ? true }:

pkgs.symlinkJoin {
  name = "obsidian-memex";
  paths = [ pkgs.obsidian ];
  nativeBuildInputs = [ pkgs.makeWrapper ];
  postBuild = ''
    wrapProgram $out/bin/obsidian \
      --prefix PATH : ${pkgs.lib.makeBinPath ([ pkgs.git ] ++ pkgs.lib.optional syncEnabled pkgs.git-annex)} \
      --run ${pkgs.lib.escapeShellArg ''
        # WSLg の GPU ドライバ(d3d12 等)は /usr/lib/wsl/lib にあり nix の store には無い。
        # WSL のときだけ探索パスの末尾に足す(先頭に足すと store の同名ライブラリを食う)。
        if [ -d /usr/lib/wsl/lib ]; then
          export LD_LIBRARY_PATH="''${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}/usr/lib/wsl/lib"
        fi
      ''}
  '';

  meta = pkgs.obsidian.meta // {
    description = "Obsidian with the memex Git environment";
    mainProgram = "obsidian";
  };
}
