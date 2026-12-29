{ pkgs, skeleton }:

pkgs.writeShellApplication {
  name = "seed-vault";
  runtimeInputs = [ pkgs.coreutils pkgs.findutils ];
  text = ''
    with_obsidian=0
    link_source=
    links_only=0
    positional=()
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --link-source)
          link_source="$2"
          [[ "$link_source" = /* ]] || exit 1
          shift
          ;;
        --links-only) links_only=1 ;;
        --obsidian) with_obsidian=1 ;;
        -*) echo "seed-vault: 不明なオプション: $1" >&2; exit 1 ;;
        *) positional+=("$1") ;;
      esac
      shift
    done

    vault="''${positional[0]:-''${MEMEX_ROOT:-}}"

    if [ -z "$vault" ]; then
      echo "seed-vault: vault パスが未指定です。" >&2
      echo "  → 第1引数か環境変数 MEMEX_ROOT で vault(絶対パス)を渡してください。" >&2
      exit 1
    fi

    if [ ! -d "$vault" ]; then
      echo "seed-vault: vault が未 clone です(skip): $vault" >&2
      echo "  → ノートの private repo を clone してから再実行すれば骨格を配置します。" >&2
      exit 0
    fi

    src=${skeleton}

    # ---- .obsidian: ディレクトリ単位 ----
    if [ "$with_obsidian" -eq 1 ]; then
      if [ -e "$vault/.obsidian" ] || [ -L "$vault/.obsidian" ]; then
        echo "seed-vault: $vault/.obsidian は既に存在します(skip)。既存設定は上書きしません。" >&2
      else
        cp -r "$src/.obsidian" "$vault/.obsidian"
        chmod -R u+w "$vault/.obsidian"
        echo "seed-vault: .obsidian を配置しました: $vault/.obsidian" >&2
      fi
    fi

    # ---- それ以外: ファイル単位 ----
    # store 由来のファイルは read-only なので、置いた分だけ書き込み可能に戻す。
    placed=0
    while IFS= read -r -d "" rel; do
      case "$rel" in .obsidian/*) continue ;; esac
      dest="$vault/$rel"
      if [ -e "$dest" ] || [ -L "$dest" ]; then continue; fi
      case "$rel" in
        Desks/.gitignore|.gitattributes|.gitkeep|*/.gitkeep) source= ;;
        *) source="$link_source" ;;
      esac
      if [ -n "$source" ]; then
        mkdir -p "$(dirname "$dest")"
        ln -sT -- "$source/$rel" "$dest"
      elif [ "$links_only" -eq 0 ]; then
        mkdir -p "$(dirname "$dest")"
        cp -P "$src/$rel" "$dest"
        if [ ! -L "$dest" ]; then chmod u+w "$dest"; fi
      else
        continue
      fi
      placed=$((placed + 1))
    done < <(cd "$src" && find . \( -type f -o -type l \) -printf '%P\0')

    if [ "$placed" -gt 0 ]; then
      echo "seed-vault: 骨格を $placed 件配置しました: $vault" >&2
    fi
  '';
}
