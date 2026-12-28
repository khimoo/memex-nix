{ pkgs, excludePaths }:
pkgs.writeShellApplication {
  name = "memex-exclude";
  runtimeInputs = [ pkgs.git pkgs.coreutils pkgs.gnugrep ];
  text = ''
    cd -- "$1"
    [[ -d .git && ! -L .git ]] || { echo "Vault に .git がありません" >&2; exit 1; }
    names=(${pkgs.lib.escapeShellArgs excludePaths})
    tracked=$(git ls-files -- "''${names[@]}")
    if [[ -n "$tracked" ]]; then
      echo "除外対象に Git が追跡中のファイルがあります。移行前に確認してください。" >&2
      exit 1
    fi
    mkdir -p .git/info
    file=.git/info/exclude
    [[ ! -L $file ]] || exit 1
    for name in "''${names[@]}"; do
      rule="/$name/"
      if [[ ! -f $file ]] || ! grep -Fxq -- "$rule" "$file"; then
        printf '\n%s\n' "$rule" >> "$file"
      fi
      git check-ignore -q -- "$name/" || {
        echo "$rule が Git の除外規則に反しています" >&2
        exit 1
      }
    done
  '';
}
